//! The outbox: the tables `outbox`, `outbox_message`, `outbox_blob` and `pending_change`.
//!
//! An entry is remote work queued in the order the person made it. What a query needs of its
//! operation is a column (its kind, its draft, its raw bytes, its folder); the operation itself
//! and the undo that puts back what it changed are opaque JSON. The messages an entry acts on are
//! rows, so are the blobs its undo would restore, and so are the changes it has made to a message
//! that the server has not confirmed yet.
//!
//! Where the server holds a message is not this module's: the caller says where each message is
//! when an entry is dispatched, and `mail_logic::dispatch` decides what to send.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;

use jiff::Timestamp;
use mail_domain::{
    AccountId, BlobHash, DraftId, LabelId, MessageId, OutboxId, Patch, ProtoOp, RemoteIntent,
    RemoteRef, ThreadId, UndoId,
};
use mail_logic::dispatch::{self, Dispatch, Place};
use mail_logic::outbox::Waits;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, from_json, to_json, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, folder, label, message, remote};

mod pending;
mod settle;
#[cfg(test)]
pub(crate) mod tests;

pub use pending::{Pending, pending_for_thread};
pub use settle::{Settle, Settled, Undone, drop_superseded, settle, superseded, undo_of, withdraw};

const INSERT: &str = include_str!("../sql/outbox/insert.sql");
const GET: &str = include_str!("../sql/outbox/get.sql");
const DUE: &str = include_str!("../sql/outbox/due.sql");
const NEXT_FRESH: &str = include_str!("../sql/outbox/next_fresh.sql");
const MESSAGES: &str = include_str!("../sql/outbox/messages.sql");
const EARLIER_MESSAGES: &str = include_str!("../sql/outbox/earlier_messages.sql");
const MESSAGE_INSERT: &str = include_str!("../sql/outbox/message_insert.sql");
const BLOB_INSERT: &str = include_str!("../sql/outbox/blob_insert.sql");
const BLOBS: &str = include_str!("../sql/outbox/blobs.sql");
const PENDING_INSERT: &str = include_str!("../sql/outbox/pending_insert.sql");
const STALE_UPLOADS: &str = include_str!("../sql/outbox/stale_uploads.sql");
const UPLOAD_WAITS: &str = include_str!("../sql/outbox/upload_waits.sql");
const HASTEN_UPLOADS: &str = include_str!("../sql/outbox/hasten_uploads.sql");
const HASTEN_SEND: &str = include_str!("../sql/outbox/hasten_send.sql");
const QUEUED_LABELS: &str = include_str!("../sql/outbox/queued_labels.sql");
const UNPARK: &str = include_str!("../sql/outbox/unpark.sql");
const SUPERSEDE: &str = include_str!("../sql/outbox/supersede.sql");
const THREADS: &str = include_str!("../sql/outbox/threads.sql");
const SET_SENT_COPY: &str = include_str!("../sql/outbox/set_sent_copy.sql");
const IS_SENT_COPY: &str = include_str!("../sql/outbox/is_sent_copy.sql");
const SET_BEGUN: &str = include_str!("../sql/outbox/set_begun.sql");
const BEGUN: &str = include_str!("../sql/outbox/begun.sql");
const LEFT_ACCOUNTS: &str = include_str!("../sql/outbox/left_accounts.sql");
const FOLDER_WORK: &str = include_str!("../sql/outbox/folder_work.sql");
const FAILED_SENDS: &str = include_str!("../sql/outbox/failed_sends.sql");

/// One queued unit of remote work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: OutboxId,
    pub account: AccountId,
    /// The operation as it was queued, before its messages are addressed again at dispatch.
    pub op: ProtoOp,
    /// The act that queued it, named by the id of the patch it applied.
    pub forward: Option<UndoId>,
    /// The local messages it acts on, in the order they were named.
    pub messages: Vec<MessageId>,
    /// How many times the server has been tried with it and failed.
    pub attempts: u32,
    /// When it is next to be tried.
    pub next_attempt: Timestamp,
    /// What the last failure said.
    pub last_error: Option<String>,
    pub created: Timestamp,
    /// Whether a later entry has taken its place: it is not offered again, and whatever it did
    /// is the later one's to correct.
    pub superseded: bool,
    /// Whether an attempt has begun whose end is not written down ([`set_begun`]).
    pub begun: bool,
    /// What it waits on after a failure.
    pub waits: Waits,
}

/// What a caller says to queue one entry.
#[derive(Debug, Clone, Copy)]
pub struct Queued<'a> {
    pub account: &'a AccountId,
    /// The operation, addressed as it is to be sent.
    pub op: &'a ProtoOp,
    /// What the person asked, which says what is pending on each message and whose uploaded draft
    /// this takes the place of.
    pub intent: &'a RemoteIntent,
    /// The blob of the bytes the operation sends or uploads, if it does.
    pub raw: Option<BlobHash>,
    /// The messages the operation acts on that the server holds
    /// (`mail_logic::dispatch::addressed`), addressed again when it is sent.
    pub messages: &'a [MessageId],
    /// What puts back the local changes, if the server refuses them.
    pub undo: &'a Patch,
    /// The blobs the undo would restore, kept as long as the entry is.
    pub undo_blobs: &'a [BlobHash],
    pub forward: Option<UndoId>,
    pub now: Timestamp,
}

/// Queues an entry, due at once, with the messages it acts on and the changes it makes pending on
/// them. A new upload of a draft takes the place of those of it still queued, and inherits their
/// backoff and their wait for the person, so a server that refuses uploads is not asked again at every autosave. Its sending
/// takes their place too: what is sent is no draft.
/// [`StoreError::Conflict`] when a draft, message, blob or account it names is not stored.
pub async fn enqueue(write: &mut Write, new: &Queued<'_>) -> Result<OutboxId, StoreError> {
    let (mut attempts, mut next_attempt, mut parked) = (0_u32, new.now, 0_i64);
    let sent = match new.intent {
        RemoteIntent::Send { draft, .. } => Some(*draft),
        _ => None,
    };
    if let Some(draft) = dispatch::draft_copy_of(new.intent).or(sent) {
        let stale = sqlx::query(STALE_UPLOADS)
            .bind(new.account.as_str())
            .bind(codec::id_blob(draft.as_uuid()))
            .fetch_all(write.connection())
            .await?;
        for row in &stale {
            if matches!(new.intent, RemoteIntent::KeepDraft { .. }) {
                attempts = attempts.max(count_of(row.try_get("attempts")?)?);
                next_attempt = next_attempt.max(
                    codec::instant_from(row.try_get("next_attempt")?)
                        .map_err(unreadable("outbox next attempt"))?,
                );
                parked = parked.max(row.try_get("parked")?);
            }
            sqlx::query(SUPERSEDE)
                .bind(row.try_get::<i64, _>("id")?)
                .execute(write.connection())
                .await?;
        }
    }
    let folder = match folder_path(new.op) {
        Some(path) => folder::id_of(write, new.account, path).await?,
        None => None,
    };
    let done = sqlx::query(INSERT)
        .bind(new.account.as_str())
        .bind(codec::op_kind(new.op))
        .bind(to_json("outbox operation", new.op)?)
        .bind(draft_of(new.op).map(|draft| codec::id_blob(draft.as_uuid())))
        .bind(new.raw.as_ref().map(codec::hash_blob))
        .bind(folder)
        .bind(new.forward.map(|id| codec::id_blob(id.as_uuid())))
        .bind(i64::from(attempts))
        .bind(codec::millis(next_attempt))
        .bind(parked)
        .bind(codec::millis(new.now))
        .bind(to_json("outbox undo", new.undo)?)
        .execute(write.connection())
        .await?;
    let id = done.last_insert_rowid();
    for message in new.messages {
        sqlx::query(MESSAGE_INSERT)
            .bind(id)
            .bind(codec::id_blob(message.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    for blob in new.undo_blobs {
        sqlx::query(BLOB_INSERT)
            .bind(id)
            .bind(codec::hash_blob(blob))
            .execute(write.connection())
            .await?;
    }
    for (message, changes) in mail_logic::pending::pending_of(new.intent) {
        if changes.is_empty() {
            continue;
        }
        sqlx::query(PENDING_INSERT)
            .bind(codec::id_blob(message.as_uuid()))
            .bind(id)
            .bind(to_json("pending changes", &changes)?)
            .execute(write.connection())
            .await?;
    }
    touch(write, id).await?;
    Ok(OutboxId::from_i64(id))
}

/// What the server is asked to do for `intent`, and the messages of it the server holds, which
/// are what an entry keeps to be addressed again when it is sent
/// ([`mail_logic::dispatch::addressed`]). `None` when there is nothing to ask: the intent names
/// messages and none of them is on the server or waiting to be found there (mail composed here
/// and not yet sent has no address), or it files or copies into a label that does not exist.
///
/// An intent that names no message already held (a submission, folder work, an upload, a
/// draft's copy) is its own operation, as [`mail_logic::dispatch::unaddressed`] has it. One that
/// names messages is pointed at every address of those the server holds, and a label is
/// the name the server knows it by: the label's name, which for a filing or a copy is the
/// folder's path. A label of another account than `account` is no label here.
pub async fn resolve(
    reads: &mut impl Reads,
    account: &AccountId,
    intent: &RemoteIntent,
) -> Result<Option<(ProtoOp, Vec<MessageId>)>, StoreError> {
    if let Some(op) = dispatch::unaddressed(intent) {
        return Ok(Some((op, Vec::new())));
    }
    let named = dispatch::addressed(intent, &|_| Ok::<_, Infallible>(true))
        .unwrap_or_else(|never| match never {});
    let addresses = remote::addresses_of_each(reads, &named).await?;
    let held: HashSet<MessageId> = addresses
        .iter()
        .map(|(message, _)| *message)
        .chain(remote::unplaced::among(reads, &named).await?)
        .collect();
    let on_server = dispatch::addressed(intent, &|message| {
        Ok::<_, Infallible>(held.contains(&message))
    })
    .unwrap_or_else(|never| match never {});
    if on_server.is_empty() {
        return Ok(None);
    }
    let remotes =
        addresses
            .into_iter()
            .map(|(_, remote)| remote)
            .fold(Vec::new(), |mut remotes, remote| {
                if !remotes.contains(&remote) {
                    remotes.push(remote);
                }
                remotes
            });
    let labels = label::names(reads, account, &labels_of(intent)).await?;
    Ok(addressed_op(intent, remotes, &labels).map(|op| (op, on_server)))
}

/// The labels an intent names, those it sets first.
fn labels_of(intent: &RemoteIntent) -> Vec<LabelId> {
    match intent {
        RemoteIntent::SetLabels { add, remove, .. } => add.iter().chain(remove).copied().collect(),
        RemoteIntent::File { label, .. } | RemoteIntent::Copy { label, .. } => vec![*label],
        _ => Vec::new(),
    }
}

/// The operation of an intent on messages, pointed at `remotes`, with a label as the name it has
/// in `labels`: `None` for one that names a label with no name, and for one that names no
/// messages, which [`dispatch::unaddressed`] has the operation of.
fn addressed_op(
    intent: &RemoteIntent,
    remotes: Vec<RemoteRef>,
    labels: &HashMap<LabelId, String>,
) -> Option<ProtoOp> {
    let names = |ids: &[LabelId]| -> Vec<String> {
        ids.iter()
            .filter_map(|id| labels.get(id).cloned())
            .collect()
    };
    match intent {
        RemoteIntent::SetFlags { read, star, .. } => Some(ProtoOp::SetFlags {
            remotes,
            read: *read,
            star: *star,
        }),
        RemoteIntent::SetFlag { hue, .. } => Some(ProtoOp::SetFlag { remotes, hue: *hue }),
        RemoteIntent::SetMailbox { role, .. } => Some(ProtoOp::SetMailbox {
            remotes,
            role: *role,
        }),
        RemoteIntent::SetLabels { add, remove, .. } => Some(ProtoOp::SetLabels {
            remotes,
            add: names(add),
            remove: names(remove),
        }),
        RemoteIntent::SetKeyword {
            keyword,
            membership,
            ..
        } => Some(ProtoOp::SetKeyword {
            remotes,
            keyword: *keyword,
            membership: *membership,
        }),
        RemoteIntent::File { label, .. } => labels.get(label).map(|folder| ProtoOp::File {
            remotes,
            folder: folder.clone(),
        }),
        RemoteIntent::Copy { label, .. } => labels.get(label).map(|folder| ProtoOp::Copy {
            remotes,
            folder: folder.clone(),
        }),
        RemoteIntent::Destroy { .. } => Some(ProtoOp::Destroy { remotes }),
        RemoteIntent::Send { .. }
        | RemoteIntent::Folder(_)
        | RemoteIntent::Append { .. }
        | RemoteIntent::KeepDraft { .. }
        | RemoteIntent::DropDraft { .. } => None,
    }
}

/// The entry with this id, if it is queued.
pub async fn get(reads: &mut impl Reads, id: OutboxId) -> Result<Option<Entry>, StoreError> {
    let row = sqlx::query(GET)
        .bind(id.as_i64())
        .fetch_optional(reads.connection())
        .await?;
    match row {
        Some(row) => Ok(Some(entry_of(reads, &row).await?)),
        None => Ok(None),
    }
}

/// Writes down that entry `id`, an upload, is the copy of a message that was sent.
pub async fn set_sent_copy(write: &mut Write, id: OutboxId) -> Result<(), StoreError> {
    sqlx::query(SET_SENT_COPY)
        .bind(id.as_i64())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Whether entry `id` is the upload of a sent message's copy ([`set_sent_copy`]).
pub async fn is_sent_copy(reads: &mut impl Reads, id: OutboxId) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar::<_, bool>(IS_SENT_COPY)
        .bind(id.as_i64())
        .fetch_optional(reads.connection())
        .await?
        .is_some_and(|sent| sent))
}

/// Writes down that an attempt of an entry has begun, or that it was stopped before the server had
/// anything of it. An attempt that ends is settled ([`settle`]), which writes down that too.
pub async fn set_begun(write: &mut Write, id: OutboxId, begun: bool) -> Result<(), StoreError> {
    sqlx::query(SET_BEGUN)
        .bind(begun)
        .bind(id.as_i64())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The accounts with an attempt begun, or a draft on its way: those a send is under way for, or
/// was when a process ended.
pub async fn accounts_sending(reads: &mut impl Reads) -> Result<Vec<AccountId>, StoreError> {
    let rows: Vec<String> = sqlx::query_scalar(LEFT_ACCOUNTS)
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|account| codec::account_from(account).map_err(unreadable("outbox account")))
        .collect()
}

/// The entries of `account` with an attempt begun whose end is not written down ([`set_begun`]).
pub async fn begun(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<OutboxId>, StoreError> {
    let rows: Vec<i64> = sqlx::query_scalar(BEGUN)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    Ok(rows.into_iter().map(OutboxId::from_i64).collect())
}

/// The entries of `account` due at `now`, in the order they were queued: two operations on one
/// conversation reach the server in the order the person made them. An entry another has taken
/// the place of is not among them.
pub async fn due(
    reads: &mut impl Reads,
    account: &AccountId,
    now: Timestamp,
) -> Result<Vec<Entry>, StoreError> {
    let rows = sqlx::query(DUE)
        .bind(account.as_str())
        .bind(codec::millis(now))
        .fetch_all(reads.connection())
        .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(entry_of(reads, row).await?);
    }
    Ok(entries)
}

/// The submissions of every account that have failed and are still queued, newest first: each
/// one's [`Entry::last_error`] says why it has not gone.
pub async fn failed_sends(reads: &mut impl Reads) -> Result<Vec<Entry>, StoreError> {
    let rows = sqlx::query(FAILED_SENDS)
        .fetch_all(reads.connection())
        .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(entry_of(reads, row).await?);
    }
    Ok(entries)
}

/// Whether an upload of `draft` waits in the outbox for a time after `now`. It is made from the draft
/// as it stands when it runs, so one that waits says whatever is written until then.
pub async fn upload_waits(
    reads: &mut impl Reads,
    account: &AccountId,
    draft: DraftId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(UPLOAD_WAITS)
        .bind(account.as_str())
        .bind(codec::id_blob(draft.as_uuid()))
        .bind(codec::millis(now))
        .fetch_one(reads.connection())
        .await?)
}

/// Has every draft upload of `account` that waits its turn go at `now`.
pub async fn hasten_uploads(
    write: &mut Write,
    account: &AccountId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let done = sqlx::query(HASTEN_UPLOADS)
        .bind(account.as_str())
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::OUTBOX);
    }
    Ok(())
}

/// Has every entry of `account` parked for the person to sign in or allow Mail again
/// ([`Settled::Parked`]) go at `now`: what they have just done is what it waited for.
pub async fn unpark(
    write: &mut Write,
    account: &AccountId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let done = sqlx::query(UNPARK)
        .bind(account.as_str())
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::OUTBOX);
    }
    Ok(())
}

/// Has the submission of `draft` that waits out its Undo go at `now`. One scheduled for later
/// keeps its time.
pub async fn hasten_send(
    write: &mut Write,
    draft: DraftId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let done = sqlx::query(HASTEN_SEND)
        .bind(codec::id_blob(draft.as_uuid()))
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::OUTBOX);
    }
    Ok(())
}

/// When the next entry never yet tried is due after `after`, for a watch to wake at.
pub async fn next_fresh(
    reads: &mut impl Reads,
    account: &AccountId,
    after: Timestamp,
) -> Result<Option<Timestamp>, StoreError> {
    let next: Option<i64> = sqlx::query_scalar(NEXT_FRESH)
        .bind(account.as_str())
        .bind(codec::millis(after))
        .fetch_one(reads.connection())
        .await?;
    next.map(codec::instant_from)
        .transpose()
        .map_err(unreadable("outbox next attempt"))
}

/// The messages `dispatch` needs the places of: those of the entry and of every entry queued
/// before it on its account. Nothing for an entry that is not queued.
pub async fn dispatch_scope(
    reads: &mut impl Reads,
    id: OutboxId,
) -> Result<Vec<MessageId>, StoreError> {
    let Some(account) = account_of(reads, id).await? else {
        return Ok(Vec::new());
    };
    let mut scope = messages_of(reads, id).await?;
    for before in earlier(reads, &account, id).await? {
        for message in before {
            if !scope.contains(&message) {
                scope.push(message);
            }
        }
    }
    Ok(scope)
}

/// What an entry asks of the server now: the operation pointed at where its messages are
/// (`places` says, for each of [`dispatch_scope`]; one it does not know is gone), or that it is
/// to wait, is moot or is given up. An entry that is not queued waits.
pub async fn dispatch(
    reads: &mut impl Reads,
    id: OutboxId,
    places: &(dyn Fn(MessageId) -> Place + Sync),
) -> Result<Dispatch, StoreError> {
    let Some(entry) = get(reads, id).await? else {
        return Ok(Dispatch::Wait);
    };
    let earlier = earlier(reads, &entry.account, id).await?;
    let lookup = |message: MessageId| -> Result<Place, Infallible> { Ok(places(message)) };
    match dispatch::in_queue(&earlier, entry.op, &entry.messages, &lookup) {
        Ok(decided) => Ok(decided),
        Err(never) => match never {},
    }
}

/// The folder work queued for `account`, in the order it was queued, for a listing older than it
/// to be laid under.
pub async fn folder_work(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<mail_domain::FolderWork>, StoreError> {
    let rows = sqlx::query(FOLDER_WORK)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            match from_json::<ProtoOp>("outbox operation", &row.try_get::<String, _>("op")?)? {
                ProtoOp::Folder(work) => Ok(work),
                other => Err(StoreError::Unreadable {
                    what: "outbox operation",
                    why: codec::DecodeError::Word {
                        kind: "folder work",
                        word: codec::op_kind(&other).to_owned(),
                    },
                }),
            }
        })
        .collect()
}

/// The blobs an entry's undo would restore.
pub async fn undo_blobs(reads: &mut impl Reads, id: OutboxId) -> Result<Vec<BlobHash>, StoreError> {
    let rows = sqlx::query(BLOBS)
        .bind(id.as_i64())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            codec::hash_from(&row.try_get::<Vec<u8>, _>("blob")?).map_err(unreadable("outbox blob"))
        })
        .collect()
}

/// The draft an operation belongs to, for the entries that go with it when it is removed: its
/// submission and its upload. Not its removal from the server, which is sent after it is gone.
fn draft_of(op: &ProtoOp) -> Option<DraftId> {
    match op {
        ProtoOp::Submit { draft, .. } | ProtoOp::KeepDraft { draft, .. } => Some(*draft),
        _ => None,
    }
}

/// The path of the folder an operation is about, first.
fn folder_path(op: &ProtoOp) -> Option<&str> {
    match op {
        ProtoOp::Folder(work) => Some(work.path()),
        ProtoOp::Append { mailbox, .. }
        | ProtoOp::KeepDraft { mailbox, .. }
        | ProtoOp::DropDraft { mailbox, .. } => Some(&mailbox.path),
        ProtoOp::File { folder, .. } | ProtoOp::Copy { folder, .. } => Some(folder),
        _ => None,
    }
}

fn count_of(stored: i64) -> Result<u32, StoreError> {
    u32::try_from(stored).map_err(|_| StoreError::Unreadable {
        what: "outbox attempts",
        why: codec::DecodeError::Word {
            kind: "count",
            word: stored.to_string(),
        },
    })
}

async fn entry_of(reads: &mut impl Reads, row: &SqliteRow) -> Result<Entry, StoreError> {
    let what = "outbox entry";
    let id = OutboxId::from_i64(row.try_get("id")?);
    Ok(Entry {
        id,
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        op: from_json("outbox operation", &row.try_get::<String, _>("op")?)?,
        forward: row
            .try_get::<Option<Vec<u8>>, _>("forward_id")?
            .map(|bytes| codec::id_from(&bytes).map(UndoId::from_uuid))
            .transpose()
            .map_err(unreadable(what))?,
        messages: messages_of(reads, id).await?,
        attempts: count_of(row.try_get("attempts")?)?,
        next_attempt: codec::instant_from(row.try_get("next_attempt")?)
            .map_err(unreadable(what))?,
        last_error: row.try_get("last_error")?,
        created: codec::instant_from(row.try_get("created_at")?).map_err(unreadable(what))?,
        superseded: row.try_get("superseded")?,
        begun: row.try_get("begun")?,
        waits: match row.try_get("parked")? {
            true => Waits::Person,
            false => Waits::Retry,
        },
    })
}

/// The label changes `account` has queued, by message, each message's in queue order: names as
/// the server knows them, which a rename or a delete has already forgotten here.
pub async fn queued_labels(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<HashMap<MessageId, Vec<ProtoOp>>, StoreError> {
    let rows = sqlx::query(QUEUED_LABELS)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    let mut queued: HashMap<MessageId, Vec<ProtoOp>> = HashMap::new();
    for row in &rows {
        let message = message::message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
        let op = from_json("outbox operation", &row.try_get::<String, _>("op")?)?;
        queued.entry(message).or_default().push(op);
    }
    Ok(queued)
}

async fn messages_of(reads: &mut impl Reads, id: OutboxId) -> Result<Vec<MessageId>, StoreError> {
    let rows = sqlx::query(MESSAGES)
        .bind(id.as_i64())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| message::message_id(&row.try_get::<Vec<u8>, _>("message")?))
        .collect()
}

/// The messages of each entry queued before `id` on `account`, an entry at a time in queue order.
async fn earlier(
    reads: &mut impl Reads,
    account: &AccountId,
    id: OutboxId,
) -> Result<Vec<Vec<MessageId>>, StoreError> {
    let rows = sqlx::query(EARLIER_MESSAGES)
        .bind(account.as_str())
        .bind(id.as_i64())
        .fetch_all(reads.connection())
        .await?;
    let mut by_entry: Vec<(i64, Vec<MessageId>)> = Vec::new();
    for row in &rows {
        let entry: i64 = row.try_get("outbox")?;
        let message = message::message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
        match by_entry.last_mut() {
            Some((last, messages)) if *last == entry => messages.push(message),
            _ => by_entry.push((entry, vec![message])),
        }
    }
    Ok(by_entry.into_iter().map(|(_, messages)| messages).collect())
}

async fn account_of(reads: &mut impl Reads, id: OutboxId) -> Result<Option<AccountId>, StoreError> {
    let row = sqlx::query(GET)
        .bind(id.as_i64())
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| {
        codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable("outbox entry"))
    })
    .transpose()
}

/// Says the outbox changed, and the threads of the messages an entry acts on or has made changes
/// to, which show those changes.
async fn touch(write: &mut Write, id: i64) -> Result<(), StoreError> {
    write.touch(Areas::OUTBOX);
    for thread in threads_of(write, id).await? {
        write.touch_thread(thread);
    }
    Ok(())
}

async fn threads_of(reads: &mut impl Reads, id: i64) -> Result<Vec<ThreadId>, StoreError> {
    let rows = sqlx::query(THREADS)
        .bind(id)
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| crate::thread::thread_id(&row.try_get::<Vec<u8>, _>("thread")?))
        .collect()
}

/// The places of messages as a lookup: a message not named is gone.
pub fn places_of(places: &HashMap<MessageId, Place>) -> impl Fn(MessageId) -> Place + '_ {
    move |message| places.get(&message).cloned().unwrap_or(Place::Gone)
}
