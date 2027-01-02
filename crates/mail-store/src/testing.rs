//! What a test starts from: a temporary store, the smallest valid rows written through the real
//! write functions, and the few things only a test does to a store, each as a function of its
//! own and none handing out a connection.
//!
//! Behind the `testing` feature, which a crate enables for its tests and the program never does.
//! Nothing above the store speaks SQL, so what a test needs that no path of the program does (a
//! row with nothing in it, a count of a table, a refusal of writes) is asked for here.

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
pub use crate::draft::Waits;

/// Runs a write on `$store`, binding it as `$w` in `$body`, and commits it: the body's value and
/// the topics the commit said.
macro_rules! committed {
    ($store:expr, $w:ident => $body:expr) => {{
        let mut $w = $store.write().await.unwrap();
        let out = $body;
        (out, $w.commit().await.unwrap())
    }};
}
#[cfg(test)]
pub(crate) use committed;

/// A store in a temporary folder, which goes when the folder does: keep it as long as the store.
pub async fn open() -> (TempDir, Store) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(&folder.path().join("mail.db")).await.unwrap();
    (folder, store)
}

/// [`open`], then the runtime's clock paused, for a test that steps time itself. The store is
/// opened on a running clock: the pool waits for its connections with a timer, which a paused
/// clock with nothing else to do would fire at once.
pub async fn open_paused() -> (TempDir, Store) {
    let opened = open().await;
    tokio::time::pause();
    opened
}

/// The account with this id.
pub fn id(text: &str) -> AccountId {
    AccountId::parse(text).unwrap()
}

/// The instant `ms` milliseconds after the epoch.
pub fn at(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap()
}

fn endpoint(host: &str, port: u16) -> Endpoint {
    Endpoint {
        host: host.to_owned(),
        port,
        tls: Tls::Implicit,
    }
}

/// A plan for an account at `address`: IMAP in, SMTP out, one password.
pub fn plan(address: &str) -> AccountPlan {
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

/// What a server that keeps no labels, polls, and cannot move or expunge says of itself.
pub fn caps() -> AccountCaps {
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

/// An identity of `account` sending as `email`, under a new id.
pub fn identity(account: &AccountId, email: &str, default: IsDefault) -> Identity {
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
pub async fn add(store: &Store, account: &AccountId, address: &str) {
    let plan = plan(address);
    let caps = caps();
    committed!(store, w => account::put(
        &mut w,
        &NewAccount { id: account, plan: &plan, caps: Some(&caps), at: at(1) },
    )
    .await
    .unwrap());
}

/// Writes and commits an account by `plan`, with the plan's identities and caps `caps` if given:
/// the shape `mailo account add` leaves.
pub async fn add_planned(
    store: &Store,
    account: &AccountId,
    plan: &AccountPlan,
    caps: Option<&AccountCaps>,
) {
    committed!(store, w => account::put(
        &mut w,
        &NewAccount { id: account, plan, caps, at: at(1) },
    )
    .await
    .unwrap());
}

/// Replaces `account`'s caps with `caps`, and commits.
pub async fn set_caps(store: &Store, account: &AccountId, caps: &AccountCaps) {
    committed!(store, w => account::put_caps(&mut w, account, caps).await.unwrap());
}

/// Says that `message` is at `remote` on `account`'s server, and commits.
pub async fn remote_at(
    store: &Store,
    account: &AccountId,
    remote: &mail_domain::RemoteRef,
    message: mail_domain::MessageId,
) {
    committed!(store, w => crate::remote::put(&mut w, account, remote, message).await.unwrap());
}

/// Sets the largest message `account`'s sending server takes, and commits.
pub async fn put_send_limit(store: &Store, account: &AccountId, octets: Option<u64>) {
    committed!(store, w => account::put_send_limit(&mut w, account, octets).await.unwrap());
}

/// Stores `bytes` as a blob, and commits; its hash.
pub async fn put_blob(store: &Store, bytes: &[u8]) -> mail_domain::BlobHash {
    committed!(store, w => crate::blob::put(&mut w, bytes).await.unwrap()).0
}

/// Marks `ids` as found by a server search at `now`, and commits.
pub async fn mark_found(
    store: &Store,
    account: &AccountId,
    ids: &[mail_domain::MessageId],
    now: Timestamp,
) {
    committed!(store, w => crate::message::mark_found(&mut w, account, ids, now).await.unwrap());
}

/// Which of `remotes` hold a message here, and which.
pub async fn held_at(
    store: &Store,
    account: &AccountId,
    remotes: &[mail_domain::RemoteRef],
) -> Vec<(mail_domain::RemoteRef, mail_domain::MessageId)> {
    let mut read = store.read().await.unwrap();
    crate::remote::held_at(&mut read, account, remotes)
        .await
        .unwrap()
}

/// What `account`'s outbox hands out at `now`.
pub async fn outbox_due(
    store: &Store,
    account: &AccountId,
    now: Timestamp,
) -> Vec<crate::outbox::Entry> {
    let mut read = store.read().await.unwrap();
    crate::outbox::due(&mut read, account, now).await.unwrap()
}

/// Leaves `draft` in `state` as of `now`, as the outbox does when it moves one on, and commits.
pub async fn set_draft_state(
    store: &Store,
    draft: mail_domain::DraftId,
    state: &mail_domain::SendState,
    now: Timestamp,
) {
    let mut write = store.write().await.unwrap();
    crate::draft::set_state(&mut write, draft, state, now)
        .await
        .unwrap();
    write.commit().await.unwrap();
}

/// The bytes of the blob `hash`; a blob not held fails the test.
pub async fn blob_bytes(store: &Store, hash: &mail_domain::BlobHash) -> Vec<u8> {
    let mut read = store.read().await.unwrap();
    crate::blob::get(&mut read, hash)
        .await
        .unwrap()
        .expect("the blob is held")
}

/// Replaces `account`'s folders with `folders`, each with the role its special use names, as a
/// server's listing does, and commits.
pub async fn put_folders(store: &Store, account: &AccountId, folders: &[Folder]) {
    let listing: Vec<crate::folder::Listed> = folders
        .iter()
        .map(|folder| crate::folder::Listed {
            folder: folder.clone(),
            role: folder.special.and_then(SpecialUse::role),
        })
        .collect();
    committed!(store, w => crate::folder::replace_listing(&mut w, account, &listing).await.unwrap());
}

/// Marks `id` to be read again, as a migration marks what an older reading got wrong, and commits.
pub async fn mark_reread(store: &Store, id: mail_domain::MessageId) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/reread_mark.sql"))
            .bind(crate::codec::id_blob(id.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// Writes `group` as it is, members the book does not hold included, and commits.
pub async fn put_group(store: &Store, group: &crate::contact::Group) {
    committed!(store, w => crate::contact::put_group(&mut w, group).await.unwrap());
}

/// A folder of `account` at `path`, subscribed, that holds mail, with the special use `special`.
pub fn folder(account: &AccountId, path: &str, special: Option<SpecialUse>) -> Folder {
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
pub async fn bare_thread(store: &Store, account: &AccountId) -> mail_domain::ThreadId {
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
pub async fn bare_message(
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
pub fn hash(seed: u8) -> mail_domain::BlobHash {
    mail_domain::BlobHash::from_bytes([seed; 32])
}

/// Puts a row in the blob table for `hash`, as the blob module would have when it stored the bytes.
pub async fn blob(write: &mut crate::Write, hash: mail_domain::BlobHash) {
    use crate::transaction::sealed::Sealed;
    sqlx::query("INSERT OR IGNORE INTO blob (hash, size, stored_at) VALUES (?, 1, 0)")
        .bind(hash.as_bytes().to_vec())
        .execute(write.connection())
        .await
        .unwrap();
}

/// The `Message-ID` `text`.
pub fn rfc(text: &str) -> mail_domain::RfcMessageId {
    mail_domain::RfcMessageId::parse(text).unwrap()
}

/// A person with no name at `email`.
pub fn person(email: &str) -> Address {
    Address::new(email.parse().unwrap())
}

/// The smallest valid message of `account` in `thread`: headers only, unread, in the inbox, from
/// ada to bob, dated `n` seconds after the epoch, keyed by an id made of `n`.
pub fn record(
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
        marks: mail_domain::ReplyMarks::empty(),
        role: mail_domain::MailboxRole::Inbox,
        labels: Vec::new(),
        body: crate::message::Body::Headers,
        parts: Vec::new(),
    }
}

/// Writes and commits a label of `account` named `name`.
pub async fn label(store: &Store, account: &AccountId, name: &str) -> mail_domain::LabelId {
    let (id, _) =
        committed!(store, w => crate::label::create(&mut w, account, name).await.unwrap());
    id
}

/// Writes and commits `records` at the time `now`.
pub async fn put(store: &Store, records: &[crate::message::Record]) {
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

/// Copies of drafts that `account`'s server holds and this client did not take, each waiting for
/// `waits`.
pub async fn left_on_the_server(
    store: &Store,
    account: &AccountId,
    copies: &[mail_domain::RemoteRef],
    waits: &Waits,
) {
    let mut write = store.write().await.unwrap();
    for copy in copies {
        crate::draft::refuse(&mut write, account, copy, None, waits)
            .await
            .unwrap();
    }
    write.commit().await.unwrap();
}

/// Writes and commits an identity of `account` sending as `email`.
pub async fn add_identity(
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
pub fn draft(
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
        original: None,
        automatic: false,
        state: mail_domain::SendState::Editing,
        updated: at(updated),
    }
}

/// Writes and commits a [`draft`] from `account`'s default identity.
pub async fn put_draft(store: &Store, account: &AccountId, subject: &str) {
    let mut write = store.write().await.unwrap();
    let identities = account::identities(&mut write, account).await.unwrap();
    let from = identities.first().expect("the account has an identity").id;
    let draft = draft(account, from, subject, 0);
    crate::draft::put(&mut write, &draft).await.unwrap();
    write.commit().await.unwrap();
}

/// The smallest valid template of `account` from `identity`, called `name`.
pub fn template(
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
pub async fn bare_outbox(store: &Store, account: &AccountId) -> mail_domain::OutboxId {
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

/// Queues, and commits, a change of `account`'s that names no message, due at `due`.
pub async fn queue_until(store: &Store, account: &AccountId, due: Timestamp) {
    use mail_domain::{ChangeId, Patch, ProtoOp, RemoteIntent};
    committed!(store, w => crate::outbox::enqueue(&mut w, &crate::outbox::Queued {
        account,
        op: &ProtoOp::Destroy { remotes: Vec::new() },
        intent: &RemoteIntent::Destroy { messages: Vec::new() },
        raw: None,
        messages: &[],
        undo: &Patch { id: ChangeId::generate(), changes: Vec::new() },
        undo_blobs: &[],
        forward: None,
        now: due,
    })
    .await
    .unwrap());
}

/// Writes and commits the folders at `paths` of `account`.
pub async fn folders(store: &Store, account: &AccountId, paths: &[&str]) {
    committed!(store, w => for path in paths {
        crate::folder::put(&mut w, account, &folder(account, path, None)).await.unwrap();
    });
}

// ---- what only a test asks of a store

/// The tables [`count`] counts the rows of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Account,
    Identity,
    Folder,
    Label,
    Thread,
    Message,
    Attachment,
    Blob,
    BlobCut,
    Outbox,
    OutboxMessage,
    PendingChange,
    Draft,
    Template,
    Contact,
    RemoteImap,
    RemotePop3,
    RemoteGraph,
    RemoteJmap,
    Unplaced,
    SyncState,
}

impl Table {
    /// The table's name.
    fn name(self) -> &'static str {
        match self {
            Table::Account => "account",
            Table::Identity => "identity",
            Table::Folder => "folder",
            Table::Label => "label",
            Table::Thread => "thread",
            Table::Message => "message",
            Table::Attachment => "attachment",
            Table::Blob => "blob",
            Table::BlobCut => "blob_cut",
            Table::Outbox => "outbox",
            Table::OutboxMessage => "outbox_message",
            Table::PendingChange => "pending_change",
            Table::Draft => "draft",
            Table::Template => "template",
            Table::Contact => "contact",
            Table::RemoteImap => "remote_imap",
            Table::RemotePop3 => "remote_pop3",
            Table::RemoteGraph => "remote_graph",
            Table::RemoteJmap => "remote_jmap",
            Table::Unplaced => "unplaced",
            Table::SyncState => "sync_state",
        }
    }
}

/// How many rows `table` holds.
pub async fn count(store: &Store, table: Table) -> u64 {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    let counted: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM {}",
        table.name()
    )))
    .fetch_one(read.connection())
    .await
    .unwrap();
    u64::try_from(counted).unwrap()
}

/// `$call` in a write of its own, committed after it, as an entry point would: `$write` names
/// the transaction inside `$call`. A test's shorthand; it unwraps, so a failure fails the test.
///
/// ```ignore
/// let draft = mail_store::in_write!(store, |write| draft_new(&mut write, ..).await.unwrap());
/// ```
#[macro_export]
macro_rules! in_write {
    ($store:expr, |$write:ident| $call:expr) => {{
        let mut $write = $store.write().await.unwrap();
        let done = $call;
        $write.commit().await.unwrap();
        done
    }};
}

/// `$call` in a read of its own: `$read` names the snapshot inside `$call`.
#[macro_export]
macro_rules! in_read {
    ($store:expr, |$read:ident| $call:expr) => {{
        let mut $read = $store.read().await.unwrap();
        $call
    }};
}

/// How many attached files' words the index holds.
pub async fn indexed_files(store: &Store) -> i64 {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar("SELECT count(*) FROM attachment_fts_docsize")
        .fetch_one(read.connection())
        .await
        .unwrap()
}

/// Writes and commits an account `id` whose plan this build cannot read, as a row an older or newer
/// build left would be.
pub async fn unreadable_account(store: &Store, id: &AccountId) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/unreadable_account.sql"))
            .bind(id.as_str())
            .bind(format!("{}@example.test", id.as_str()))
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// Every text value the database holds, one a line: what a test searches for a value that must
/// never be stored, such as a password.
pub async fn all_text(store: &Store) -> String {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    let columns: Vec<(String, String)> =
        sqlx::query_as(include_str!("../sql/fixture/text_columns.sql"))
            .fetch_all(read.connection())
            .await
            .unwrap();
    let every = columns
        .iter()
        .map(|(table, column)| {
            format!("SELECT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL")
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    // The names are the schema's own, read from it above.
    sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(every))
        .fetch_all(read.connection())
        .await
        .unwrap()
        .join("\n")
}

/// The ids of every message of `account`, oldest first.
pub async fn message_ids(store: &Store, account: &AccountId) -> Vec<mail_domain::MessageId> {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar::<_, Vec<u8>>(include_str!("../sql/fixture/message_ids.sql"))
        .bind(account.as_str())
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|bytes| crate::message::message_id(bytes).unwrap())
        .collect()
}

/// The id of every account, by id.
pub async fn account_ids(store: &Store) -> Vec<AccountId> {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar::<_, String>(include_str!("../sql/fixture/account_ids.sql"))
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|text| AccountId::parse(text).unwrap())
        .collect()
}

/// The operations queued for `account` and still offered, in the order they were queued: one a
/// later entry replaced is not.
pub async fn outbox_ops(store: &Store, account: &AccountId) -> Vec<mail_domain::ProtoOp> {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar::<_, String>(include_str!("../sql/fixture/outbox_ops.sql"))
        .bind(account.as_str())
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|text| crate::codec::from_json("outbox operation", text).unwrap())
        .collect()
}

/// What the last failure of each queued entry said, in the order they were queued; `None` for an
/// entry that has not failed.
pub async fn outbox_errors(store: &Store) -> Vec<Option<String>> {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(include_str!("../sql/fixture/outbox_errors.sql"))
        .fetch_all(read.connection())
        .await
        .unwrap()
}

/// Empties the outbox.
pub async fn clear_outbox(store: &Store) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/clear_outbox.sql"))
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// Leaves every stored rule unreadable, as a newer version's could be.
pub async fn unreadable_rules(store: &Store) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/unreadable_rules.sql"))
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// Removes every identity of `account`, which the program never leaves an account without.
pub async fn delete_identities(store: &Store, account: &AccountId) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/delete_identities.sql"))
            .bind(account.as_str())
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// Removes the row of `account` and, with it, everything the schema hangs off it.
pub async fn delete_account_row(store: &Store, account: &AccountId) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/delete_account_row.sql"))
            .bind(account.as_str())
            .execute(w.connection())
            .await
            .unwrap();
        // As `account::remove` says it: everything that read the account is stale.
        w.touch_account(account.clone());
        w.touch_every_thread();
        w.touch(crate::Areas::all());
    });
}

/// After this the database refuses to queue an entry, as a full disk would, so a write that
/// queues one fails as a whole.
pub async fn refuse_outbox_writes(store: &Store) {
    refuse(
        store,
        include_str!("../sql/fixture/refuse_outbox_writes.sql"),
    )
    .await;
}

/// After this the database refuses to queue a message to be sent, and nothing else.
pub async fn refuse_submissions(store: &Store) {
    refuse(store, include_str!("../sql/fixture/refuse_submissions.sql")).await;
}

/// Damages the small blob `hash`, so that it is there and cannot be read.
pub async fn damage_blob(store: &Store, hash: &mail_domain::BlobHash) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/damage_blob.sql"))
            .bind(crate::codec::hash_blob(hash))
            .execute(w.connection())
            .await
            .unwrap();
    });
}

/// After this the database refuses to say that a draft was sent or failed to be, as a full disk
/// would, so a write that says so fails as a whole.
pub async fn refuse_draft_ends(store: &Store) {
    refuse(store, include_str!("../sql/fixture/refuse_draft_ends.sql")).await;
}

/// After this the database refuses to change a draft, as a full disk would.
pub async fn refuse_draft_writes(store: &Store) {
    refuse(
        store,
        include_str!("../sql/fixture/refuse_draft_writes.sql"),
    )
    .await;
}

/// Undoes [`refuse_draft_writes`], as space made on the disk would.
pub async fn take_draft_writes(store: &Store) {
    refuse(store, include_str!("../sql/fixture/take_draft_writes.sql")).await;
}

/// After this the database refuses to add a contact, as a full disk would.
pub async fn refuse_contact_writes(store: &Store) {
    refuse(
        store,
        include_str!("../sql/fixture/refuse_contact_writes.sql"),
    )
    .await;
}

/// Runs `trigger`, which makes the writing connection abort writes to one table, or no longer.
async fn refuse(store: &Store, trigger: &'static str) {
    use crate::transaction::sealed::Sealed;
    committed!(store, w => {
        sqlx::raw_sql(trigger).execute(w.connection()).await.unwrap();
    });
}

/// A page of the threads of `scope` that match `filter`, newest first: the list, with a filter.
/// `now` resolves the filter's relative dates and its snooze.
pub async fn listed(
    reads: &mut impl crate::Reads,
    filter: &mail_domain::Filter,
    scope: &crate::thread::Scope,
    now: Timestamp,
    page: &mail_domain::PageReq,
) -> Result<mail_domain::Page<crate::thread::ThreadRow>, crate::StoreError> {
    crate::thread::page(
        reads,
        &crate::thread::ListQuery {
            scope: scope.clone(),
            filter: filter.clone(),
            now,
            order: crate::thread::ThreadOrder::Date,
            dir: mail_domain::SortDir::Desc,
            unread_only: false,
            snoozed_past: None,
            page: page.clone(),
        },
    )
    .await
}

/// Whether `message` is in Trash to be erased as soon as its server holds it there.
pub async fn erased_soon(reads: &mut impl crate::Reads, message: mail_domain::MessageId) -> bool {
    crate::message::binned(reads)
        .await
        .unwrap()
        .iter()
        .any(|binned| binned.message == message && binned.soon)
}
