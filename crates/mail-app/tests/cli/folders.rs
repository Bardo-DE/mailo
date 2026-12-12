//! `mailo folder` against a real store: what changes here at once, what is queued for the
//! server, and what is refused before anything is.

use jiff::Timestamp;
use mail_app::cli;
use mail_core::{SqliteStore, Store};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

fn run(store: &Arc<SqliteStore>, words: &str) -> Result<String, String> {
    let args: Vec<String> = words.split(' ').map(str::to_owned).collect();
    let command = cli::parse(&args)?;
    cli::run(&crate::cli_mail::mail_at(store, now()), &command)
}

const IMAP: &str = "me@nowhere.example";
const POP: &str = "you@nowhere.example";

/// Write an account as `account add` would, without going near a credential.
fn configure(store: &SqliteStore, id: AccountId, preset: presets::Preset) {
    mail_core::fixtures::seed::seed_account_plan(
        store,
        id.clone(),
        &preset.plan.address,
        &preset.plan,
        Some(now()),
    );
    store.put_caps(id, &preset.expected_caps, now()).unwrap();
}

/// A store with one IMAP account whose folders have been listed, and one POP3 account.
fn store() -> (Arc<SqliteStore>, tempfile::TempDir, AccountId) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::in_memory(dir.path()).unwrap();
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
    );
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
    );
    let folder = |path: &str, special: Option<SpecialUse>| Folder {
        account: account.clone(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special,
        subscription: Subscription::Subscribed,
        holds: Holds::Mail,
    };
    store
        .put_folders(
            account.clone(),
            vec![
                folder("INBOX", None),
                folder("Sent", Some(SpecialUse::Sent)),
                folder("Work", None),
            ],
        )
        .unwrap();
    (Arc::new(store), dir, account)
}

fn queued(store: &SqliteStore, account: AccountId) -> Vec<ProtoOp> {
    store
        .outbox_due(account, now())
        .unwrap()
        .into_iter()
        .map(|e| e.op)
        .collect()
}

#[test]
fn a_new_folder_is_listed_at_once_and_queued_for_the_server() {
    let (store, _dir, account) = store();
    let before = queued(&store, account.clone()).len();

    let said = run(&store, &format!("folder new {IMAP} Receipts")).unwrap();
    assert!(said.contains("created Receipts"), "{said}");

    let listed = run(&store, &format!("folder list {IMAP}")).unwrap();
    assert!(listed.contains("  Receipts\n"), "{listed}");
    assert_eq!(
        queued(&store, account)[before..],
        [ProtoOp::Folder(FolderWork::Create {
            path: "Receipts".to_owned()
        })]
    );
}

#[test]
fn the_listing_marks_what_cannot_be_moved() {
    let (store, _dir, _account) = store();
    let listed = run(&store, "folder list").unwrap();
    assert!(listed.contains("  Sent  (sent)\n"), "{listed}");
    assert!(listed.contains("  INBOX  (inbox)\n"), "{listed}");
    assert!(listed.contains("POP3 has one mailbox"), "{listed}");
}

#[test]
fn a_rename_moves_it_here_and_queues_the_rename() {
    let (store, _dir, account) = store();
    run(&store, &format!("folder rename {IMAP} Work Jobs")).unwrap();
    let paths: Vec<String> = store
        .folders(account.clone())
        .unwrap()
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(paths, ["INBOX", "Jobs", "Sent"]);
    assert!(
        queued(&store, account).contains(&ProtoOp::Folder(FolderWork::Rename {
            from: "Work".to_owned(),
            to: "Jobs".to_owned(),
        }))
    );
}

#[test]
fn the_sent_folder_and_the_inbox_are_refused_by_name() {
    let (store, _dir, account) = store();
    let before = queued(&store, account.clone()).len();
    let error = run(
        &store,
        &format!("folder delete {IMAP} Sent --with-messages"),
    )
    .unwrap_err();
    assert!(error.contains("Sent folder"), "{error}");
    let error = run(&store, &format!("folder rename {IMAP} INBOX Old")).unwrap_err();
    assert!(error.contains("Inbox folder"), "{error}");
    assert_eq!(queued(&store, account).len(), before, "nothing was queued");
}

/// A folder holding mail this client has synced is refused without the option, and allowed
/// with it.
#[test]
fn deleting_a_folder_with_mail_in_it_needs_saying_so() {
    let (store, _dir, account) = store();
    store
        .ingest(
            account.clone(),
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
                    key: MessageKey::Rfc(
                        mail_domain::RfcMessageId::parse("m5@example.test").unwrap(),
                    ),
                    raw: BlobHash::of(b"raw message"),
                    message: message(account),
                }],
                flags: vec![],
                flag_colors: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();

    let error = run(&store, &format!("folder delete {IMAP} Work")).unwrap_err();
    assert!(error.contains("holds 1 message"), "{error}");
    assert!(
        run(&store, &format!("folder list {IMAP}"))
            .unwrap()
            .contains("  Work\n")
    );

    run(
        &store,
        &format!("folder delete {IMAP} Work --with-messages"),
    )
    .unwrap();
    assert!(
        !run(&store, &format!("folder list {IMAP}"))
            .unwrap()
            .contains("Work")
    );
}

#[test]
fn a_pop3_account_is_told_it_has_no_folders() {
    let (store, _dir, _account) = store();
    let error = run(&store, &format!("folder new {POP} Receipts")).unwrap_err();
    assert!(error.contains("POP3"), "{error}");
}

#[test]
fn an_unknown_account_is_named() {
    let (store, _dir, _account) = store();
    let error = run(&store, "folder new nobody@nowhere.example Receipts").unwrap_err();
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
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}
