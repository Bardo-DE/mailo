//! `mailo folder` against a real store: what changes here at once, what is queued for the
//! server, and what is refused before anything is.

use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

async fn run(store: &Arc<Store>, words: &str) -> Result<String, String> {
    let args: Vec<String> = words.split(' ').map(str::to_owned).collect();
    let command = crate::cli_mail::parse(&args)?;
    cli::run(&crate::cli_mail::mail_at(store, now()), &command).await
}

const IMAP: &str = "me@nowhere.example";
const POP: &str = "you@nowhere.example";

/// Write an account as `account add` would, without going near a credential.
async fn configure(store: &Store, id: AccountId, preset: presets::Preset) {
    mail_core::fixtures::seed::add_planned(store, &id, &preset.plan, Some(&preset.expected_caps))
        .await;
}

/// A store with one IMAP account whose folders have been listed, and one POP3 account.
async fn store() -> (Arc<Store>, tempfile::TempDir, AccountId) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    let account = account_id_from_uuid(uuid::Uuid::from_u128(0xa1));
    configure(
        &store,
        account.clone(),
        presets::manual(
            IMAP,
            &presets::Manual {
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
            },
            now(),
        ),
    )
    .await;
    configure(
        &store,
        account_id_from_uuid(uuid::Uuid::from_u128(0xa2)),
        presets::manual_pop3(
            POP,
            &presets::ManualPop3 {
                pop3: mail_domain::Endpoint {
                    host: "pop.nowhere.example".to_owned(),
                    port: 995,
                    tls: mail_domain::Tls::Implicit,
                },
                smtp: mail_domain::Endpoint {
                    host: "smtp.nowhere.example".to_owned(),
                    port: 465,
                    tls: mail_domain::Tls::Implicit,
                },
                login: None,
            },
        ),
    )
    .await;
    let folder = |path: &str, special: Option<SpecialUse>| Folder {
        account: account.clone(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special,
        subscription: Subscription::Subscribed,
        holds: Holds::Mail,
    };
    mail_core::fixtures::seed::put_folders(
        &store,
        &account,
        &[
            folder("INBOX", None),
            folder("Sent", Some(SpecialUse::Sent)),
            folder("Work", None),
        ],
    )
    .await;
    (Arc::new(store), dir, account)
}

async fn queued(store: &Store, account: AccountId) -> Vec<ProtoOp> {
    mail_core::fixtures::seed::outbox_ops(store, &account).await
}

#[tokio::test]
async fn a_new_folder_is_listed_at_once_and_queued_for_the_server() {
    let (store, _dir, account) = store().await;
    let before = queued(&store, account.clone()).await.len();

    let said = run(&store, &format!("folder new {IMAP} Receipts"))
        .await
        .unwrap();
    assert!(said.contains("created Receipts"), "{said}");

    let listed = run(&store, &format!("folder list {IMAP}")).await.unwrap();
    assert!(listed.contains("  Receipts\n"), "{listed}");
    assert_eq!(
        queued(&store, account).await[before..],
        [ProtoOp::Folder(FolderWork::Create {
            path: "Receipts".to_owned()
        })]
    );
}

#[tokio::test]
async fn the_listing_marks_what_cannot_be_moved() {
    let (store, _dir, _account) = store().await;
    let listed = run(&store, "folder list").await.unwrap();
    assert!(listed.contains("  Sent  (sent)\n"), "{listed}");
    assert!(listed.contains("  INBOX  (inbox)\n"), "{listed}");
    assert!(listed.contains("POP3 has one mailbox"), "{listed}");
}

#[tokio::test]
async fn a_rename_moves_it_here_and_queues_the_rename() {
    let (store, _dir, account) = store().await;
    run(&store, &format!("folder rename {IMAP} Work Jobs"))
        .await
        .unwrap();
    let roster = crate::cli_mail::mail_at(&store, now())
        .roster()
        .await
        .unwrap();
    let listed = mail_core::fixtures::in_read!(store, |read| {
        mail_core::folder::list(&mut read, &roster, Some(account.clone()))
            .await
            .unwrap()
    });
    let [one] = listed.as_slice() else {
        panic!("one account listed: {listed:?}");
    };
    let mail_core::folder::Listing::Folders(folders) = &one.listing else {
        panic!("folders listed: {:?}", one.listing);
    };
    let paths: Vec<&str> = folders.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["INBOX", "Jobs", "Sent"]);
    assert!(
        queued(&store, account)
            .await
            .contains(&ProtoOp::Folder(FolderWork::Rename {
                from: "Work".to_owned(),
                to: "Jobs".to_owned(),
            }))
    );
}

#[tokio::test]
async fn the_sent_folder_and_the_inbox_are_refused_by_name() {
    let (store, _dir, account) = store().await;
    let before = queued(&store, account.clone()).await.len();
    let error = run(
        &store,
        &format!("folder delete {IMAP} Sent --with-messages"),
    )
    .await
    .unwrap_err();
    assert!(error.contains("Sent folder"), "{error}");
    let error = run(&store, &format!("folder rename {IMAP} INBOX Old"))
        .await
        .unwrap_err();
    assert!(error.contains("Inbox folder"), "{error}");
    assert_eq!(
        queued(&store, account).await.len(),
        before,
        "nothing was queued"
    );
}

/// A folder holding mail this client has synced is refused without the option, and allowed
/// with it.
#[tokio::test]
async fn deleting_a_folder_with_mail_in_it_needs_saying_so() {
    let (store, _dir, account) = store().await;
    let raw = mail_core::fixtures::seed::put_blob(&store, b"raw message").await;
    mail_core::write::ingest(
        &store,
        &account,
        Ingest {
            mailbox: MailboxRef {
                account: account.clone(),
                path: "Work".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: "Work".to_owned(),
                    uidvalidity: 1,
                    uid: 5,
                },
                key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("m5@example.test").unwrap()),
                raw,
                message: message(account.clone()),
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

    let error = run(&store, &format!("folder delete {IMAP} Work"))
        .await
        .unwrap_err();
    assert!(error.contains("holds 1 message"), "{error}");
    assert!(
        run(&store, &format!("folder list {IMAP}"))
            .await
            .unwrap()
            .contains("  Work\n")
    );

    run(
        &store,
        &format!("folder delete {IMAP} Work --with-messages"),
    )
    .await
    .unwrap();
    assert!(
        !run(&store, &format!("folder list {IMAP}"))
            .await
            .unwrap()
            .contains("Work")
    );
}

#[tokio::test]
async fn a_pop3_account_is_told_it_has_no_folders() {
    let (store, _dir, _account) = store().await;
    let error = run(&store, &format!("folder new {POP} Receipts"))
        .await
        .unwrap_err();
    assert!(error.contains("POP3"), "{error}");
}

#[tokio::test]
async fn an_unknown_account_is_named() {
    let (store, _dir, _account) = store().await;
    let error = run(&store, "folder new nobody@nowhere.example Receipts")
        .await
        .unwrap_err();
    assert!(error.contains("nobody@nowhere.example"), "{error}");
}

fn message(account: AccountId) -> Message {
    Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account,
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("m5@example.test").unwrap()),
        date: now(),
        from: Some(Address {
            name: None,
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "in Work".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}
