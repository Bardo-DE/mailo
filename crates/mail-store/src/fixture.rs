//! What the table modules' tests start from: a temporary store and the smallest valid rows.

use std::time::Duration;

use jiff::Timestamp;
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, Address, ArchiveMeans, AuthPlan, Condstore,
    ConnectionBudget, Endpoint, ExpungeMeans, Folder, FolderRoles, Holds, Identity, IdentityId,
    Incoming, IsDefault, MoveExt, Outgoing, SaslMech, ServerLabels, ServerThreads, SpecialUse,
    Subscription, Supported, Tls, Username, WatchMode,
};
use tempfile::TempDir;

use crate::Store;
use crate::account::{self, NewAccount};

/// Runs a write on `$store`, binding it as `$w` in `$body`, and commits it: the body's value and
/// the topics the commit said.
macro_rules! committed {
    ($store:expr, $w:ident => $body:expr) => {{
        let mut $w = $store.write().await.unwrap();
        let out = $body;
        (out, $w.commit().await.unwrap())
    }};
}
pub(crate) use committed;

pub(crate) async fn open() -> (TempDir, Store) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(&folder.path().join("mail.db")).await.unwrap();
    (folder, store)
}

pub(crate) fn id(text: &str) -> AccountId {
    AccountId::parse(text).unwrap()
}

/// The instant `ms` milliseconds after the epoch.
pub(crate) fn at(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap()
}

fn endpoint(host: &str, port: u16) -> Endpoint {
    Endpoint {
        host: host.to_owned(),
        port,
        tls: Tls::Implicit,
    }
}

pub(crate) fn plan(address: &str) -> AccountPlan {
    AccountPlan {
        address: address.to_owned(),
        incoming: Incoming::Imap(endpoint("imap.example.test", 993)),
        outgoing: Outgoing::Smtp(endpoint("smtp.example.test", 465)),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    }
}

pub(crate) fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: at(1_000),
    }
}

pub(crate) fn identity(account: &AccountId, email: &str, default: IsDefault) -> Identity {
    Identity {
        id: IdentityId::generate(),
        account: account.clone(),
        from: Address::new(email.parse().unwrap()),
        reply_to: None,
        signature: None,
        default,
    }
}

/// Writes and commits an account at `address`, with no identity, and its caps.
pub(crate) async fn add(store: &Store, account: &AccountId, address: &str) {
    let plan = plan(address);
    let caps = caps();
    committed!(store, w => account::put(
        &mut w,
        &NewAccount { id: account, plan: &plan, caps: Some(&caps), at: at(1) },
    )
    .await
    .unwrap());
}

pub(crate) fn folder(account: &AccountId, path: &str, special: Option<SpecialUse>) -> Folder {
    Folder {
        account: account.clone(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special,
        subscription: Subscription::Subscribed,
        holds: Holds::Mail,
    }
}

/// Writes and commits a thread of `account` with nothing in it, for the tables that name a thread.
pub(crate) async fn bare_thread(store: &Store, account: &AccountId) -> mail_domain::ThreadId {
    use crate::transaction::sealed::Sealed;
    let thread = mail_domain::ThreadId::generate();
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/bare_thread.sql"))
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .bind(account.as_str())
            .execute(w.connection())
            .await
            .unwrap();
    });
    thread
}

/// Writes and commits a message of `account` in `thread` with nothing in it, for the tables that
/// name a message.
pub(crate) async fn bare_message(
    store: &Store,
    account: &AccountId,
    thread: mail_domain::ThreadId,
) -> mail_domain::MessageId {
    use crate::transaction::sealed::Sealed;
    let message = mail_domain::MessageId::generate();
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/bare_message.sql"))
            .bind(crate::codec::id_blob(message.as_uuid()))
            .bind(account.as_str())
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
    message
}

// ---- message and thread

/// A blob hash made of one byte, repeated.
pub(crate) fn hash(seed: u8) -> mail_domain::BlobHash {
    mail_domain::BlobHash::from_bytes([seed; 32])
}

/// Puts a row in the blob table for `hash`, as the blob module would have when it stored the bytes.
pub(crate) async fn blob(write: &mut crate::Write, hash: mail_domain::BlobHash) {
    use crate::transaction::sealed::Sealed;
    sqlx::query("INSERT OR IGNORE INTO blob (hash, size, stored_at) VALUES (?, 1, 0)")
        .bind(hash.as_bytes().to_vec())
        .execute(write.connection())
        .await
        .unwrap();
}

pub(crate) fn rfc(text: &str) -> mail_domain::RfcMessageId {
    mail_domain::RfcMessageId::parse(text).unwrap()
}

pub(crate) fn person(email: &str) -> Address {
    Address::new(email.parse().unwrap())
}

/// The smallest valid message of `account` in `thread`: headers only, unread, in the inbox, from
/// ada to bob, dated `n` seconds after the epoch, keyed by an id made of `n`.
pub(crate) fn record(
    account: &AccountId,
    thread: mail_domain::ThreadId,
    n: u32,
) -> crate::message::Record {
    let id = format!("m{n}@example.test");
    crate::message::Record {
        id: mail_domain::MessageId::generate(),
        thread,
        account: account.clone(),
        key: mail_domain::MessageKey::Rfc(rfc(&id)),
        rfc_message_id: Some(rfc(&id)),
        in_reply_to: None,
        references: Vec::new(),
        date: at(1_000 * i64::from(n)),
        subject: format!("Subject {n}"),
        from: Some(person("ada@example.test")),
        reply_to: Vec::new(),
        to: vec![person("bob@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        read: mail_domain::ReadState::Unread,
        star: mail_domain::Star::Unstarred,
        flag: mail_domain::Hue::Red,
        role: mail_domain::MailboxRole::Inbox,
        labels: Vec::new(),
        body: crate::message::Body::Headers,
        parts: Vec::new(),
    }
}

/// Writes and commits a label of `account` named `name`.
pub(crate) async fn label(store: &Store, account: &AccountId, name: &str) -> mail_domain::LabelId {
    let (id, _) =
        committed!(store, w => crate::label::create(&mut w, account, name).await.unwrap());
    id
}

/// Writes and commits `records` at the time `now`.
pub(crate) async fn put(store: &Store, records: &[crate::message::Record]) {
    committed!(store, w => {
        for record in records {
            for part in &record.parts {
                if let crate::message::Content::Held(hash) = part.content {
                    blob(&mut w, hash).await;
                }
            }
            if let Some(raw) = record.body.raw() {
                blob(&mut w, raw).await;
            }
        }
        crate::message::put_all(&mut w, records, at(5_000_000)).await.unwrap()
    });
}

// ---- outbox and draft

/// Writes and commits an identity of `account` sending as `email`.
pub(crate) async fn add_identity(
    store: &Store,
    account: &AccountId,
    email: &str,
    default: mail_domain::IsDefault,
) -> IdentityId {
    let identity = identity(account, email, default);
    committed!(store, w => account::insert_identity(&mut w, &identity).await.unwrap());
    identity.id
}

/// The smallest valid draft of `account` from `identity`: to bob, still being written, touched at
/// `updated` milliseconds.
pub(crate) fn draft(
    account: &AccountId,
    identity: IdentityId,
    subject: &str,
    updated: i64,
) -> crate::draft::Record {
    crate::draft::Record {
        id: mail_domain::DraftId::generate(),
        account: account.clone(),
        identity,
        to: vec![person("bob@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        reply_to: Vec::new(),
        subject: subject.to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "hello".to_owned(),
        html: None,
        attachments: Vec::new(),
        receipt: mail_domain::ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        automatic: false,
        state: mail_domain::SendState::Editing,
        updated: at(updated),
    }
}

/// The smallest valid template of `account` from `identity`, called `name`.
pub(crate) fn template(
    account: &AccountId,
    identity: IdentityId,
    name: &str,
) -> crate::draft::TemplateRecord {
    crate::draft::TemplateRecord {
        id: mail_domain::TemplateId::generate(),
        account: account.clone(),
        identity,
        name: name.to_owned(),
        to: Vec::new(),
        cc: Vec::new(),
        bcc: Vec::new(),
        reply_to: Vec::new(),
        subject: "subject".to_owned(),
        text: "body".to_owned(),
        html: None,
        attachments: Vec::new(),
        receipt: mail_domain::ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        updated: at(1),
    }
}

// ---- remote

/// Writes and commits a queued entry of `account` with nothing in it, for the tables that name one.
pub(crate) async fn bare_outbox(store: &Store, account: &AccountId) -> mail_domain::OutboxId {
    use crate::transaction::sealed::Sealed;
    let (id, _) = committed!(store, w => {
        sqlx::query_scalar::<_, i64>(include_str!("../sql/fixture/bare_outbox.sql"))
            .bind(account.as_str())
            .fetch_one(w.connection())
            .await
            .unwrap()
    });
    mail_domain::OutboxId::from_i64(id)
}

/// Writes and commits the folders at `paths` of `account`.
pub(crate) async fn folders(store: &Store, account: &AccountId, paths: &[&str]) {
    committed!(store, w => for path in paths {
        crate::folder::put(&mut w, account, &folder(account, path, None)).await.unwrap();
    });
}
