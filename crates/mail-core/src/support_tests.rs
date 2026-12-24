//! What more than one of the crate's unit tests starts from. Not compiled into the binary, and
//! named as a test file so the checks over the program's source pass it by.

use mail_domain::*;
use mail_store::{Store, Write};

pub use mail_domain::testing::{account, at, listed as summary, now};

/// A POP3 account's setup at `example.edu`, signing in as `login` (the address when `None`).
pub fn pop3(login: Option<&str>) -> mail_logic::account::Setup {
    mail_logic::account::Setup::Pop3(mail_domain::presets::ManualPop3 {
        pop3: mail_domain::Endpoint {
            host: "pop.example.edu".to_owned(),
            port: 995,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.example.edu".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: login.map(str::to_owned),
    })
}

/// A plain IMAP server's capabilities: no labels, threads, extensions or pipelining, one
/// connection, polled every five minutes. Read at [`now`], so a pass at [`now`] finds them fresh
/// and does not ask the server again.
pub fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles(Vec::new()),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

/// [`account`]'s incoming password, kept in `secrets`.
pub fn with_password(secrets: &crate::secrets::Vault, password: &str) {
    secrets
        .blocking_set(
            &crate::secrets::Entry::new(&account(), crate::secrets::Slot::IncomingPassword),
            &crate::secrets::Credential::Password(crate::secrets::SecretText::new(
                password.to_owned(),
            )),
        )
        .unwrap();
}

/// Message `n` in `store`, with `body` kept as its raw bytes, committed.
pub async fn remember(store: &Store, n: u128, subject: &str, body: &str, secs: i64) {
    let mut write = store.write().await.expect("a write");
    remember_in(&mut write, n, subject, body, secs).await;
    write.commit().await.expect("commit");
}

/// Message `n` in the transaction `write`, with `body` kept as its raw bytes.
async fn remember_in(write: &mut Write, n: u128, subject: &str, body: &str, secs: i64) {
    let raw = mail_store::blob::put(write, body.as_bytes())
        .await
        .expect("blob");
    let mut message = message(n, subject, body, secs, ReadState::Read, Star::Unstarred);
    if let Body::Present { raw: slot, .. } = &mut message.body {
        *slot = raw;
    }
    crate::write::apply(
        write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageUpsert(Box::new(message))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .expect("apply");
}

pub fn message(
    n: u128,
    subject: &str,
    body: &str,
    secs: i64,
    read: ReadState,
    star: Star,
) -> Message {
    Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
        thread: ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n)),
        account: account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")).unwrap()),
        date: at(secs),
        from: Some(Address {
            name: None,
            email: "a@b.c".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: subject.to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")),
        read,
        star,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some(body.to_owned()),
            raw: BlobHash::of(&n.to_le_bytes()),
        },
        attachments: vec![],
    }
}

/// A store with one account and a message for each of `rows` (subject, body, seconds), so
/// `mailo search` and `mail_logic::search::run` see the same rows. Keep the directory alive.
pub async fn sqlite_with(rows: &[(&str, &str, i64)]) -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "me@example.test").await;
    let mut write = store.write().await.expect("a write");
    for (i, (subject, body, secs)) in rows.iter().enumerate() {
        remember_in(&mut write, i as u128, subject, body, *secs).await;
    }
    write.commit().await.expect("commit");
    (dir, store)
}

/// Wait for `work` on a current-thread runtime of its own.
pub fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test")
        .block_on(work)
}
