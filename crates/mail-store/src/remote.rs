//! Where a message is on a server: the tables `remote_imap`, `remote_pop3`, `remote_graph` and
//! `remote_jmap`, one per protocol, each keyed by its own address.
//!
//! An address maps to a message, and a message may have many addresses (Gmail holds one message
//! in `INBOX` and in `All Mail`). A row with no message is one of two things. With `gone` set it
//! is a tombstone: the message was deleted here, and the server has not dropped it yet, so a sync
//! must not fetch it back and the queued deletion is sent to it. Without, it is an address known
//! before its message, as a Gmail thread id is. A folder is named by its row id, so renaming one
//! costs these rows nothing.
//!
//! A message is deleted with [`delete_messages`], which deals with its addresses first: they become
//! tombstones when the server is still to hear of the deletion, and go otherwise.

use std::collections::BTreeSet;

use jiff::Timestamp;
use mail_domain::{AccountId, JMAP_ALL, MailboxRef, MessageId, OutboxId, Placing, RemoteRef};
use mail_logic::dispatch::{Answered, Place};
use sqlx::Row;
use sqlx::Sqlite;
use sqlx::query::Query;
use sqlx::sqlite::{SqliteArguments, SqliteRow};

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, folder, message};

pub mod unplaced;
pub mod unreadable;

#[cfg(test)]
mod tests;

type Statement = Query<'static, Sqlite, SqliteArguments>;

/// What every address statement of one protocol is, bound by [`Key::bind`] first.
struct Statements {
    get: &'static str,
    upsert: &'static str,
    delete: &'static str,
    remap: &'static str,
    mark_unreadable: &'static str,
}

const IMAP: Statements = Statements {
    get: include_str!("../sql/remote/get_imap.sql"),
    upsert: include_str!("../sql/remote/upsert_imap.sql"),
    delete: include_str!("../sql/remote/delete_imap.sql"),
    remap: include_str!("../sql/remote/remap_imap.sql"),
    mark_unreadable: include_str!("../sql/remote/mark_unreadable_imap.sql"),
};
const POP3: Statements = Statements {
    get: include_str!("../sql/remote/get_pop3.sql"),
    upsert: include_str!("../sql/remote/upsert_pop3.sql"),
    delete: include_str!("../sql/remote/delete_pop3.sql"),
    remap: include_str!("../sql/remote/remap_pop3.sql"),
    mark_unreadable: include_str!("../sql/remote/mark_unreadable_pop3.sql"),
};
const GRAPH: Statements = Statements {
    get: include_str!("../sql/remote/get_graph.sql"),
    upsert: include_str!("../sql/remote/upsert_graph.sql"),
    delete: include_str!("../sql/remote/delete_graph.sql"),
    remap: include_str!("../sql/remote/remap_graph.sql"),
    mark_unreadable: include_str!("../sql/remote/mark_unreadable_graph.sql"),
};
const JMAP: Statements = Statements {
    get: include_str!("../sql/remote/get_jmap.sql"),
    upsert: include_str!("../sql/remote/upsert_jmap.sql"),
    delete: include_str!("../sql/remote/delete_jmap.sql"),
    remap: include_str!("../sql/remote/remap_jmap.sql"),
    mark_unreadable: include_str!("../sql/remote/mark_unreadable_jmap.sql"),
};

/// The statements of each protocol, for the ones that touch every table.
const ADDRESSES_OF: [&str; 4] = [
    include_str!("../sql/remote/addresses_of_imap.sql"),
    include_str!("../sql/remote/addresses_of_pop3.sql"),
    include_str!("../sql/remote/addresses_of_graph.sql"),
    include_str!("../sql/remote/addresses_of_jmap.sql"),
];
const TOMBSTONE: [&str; 4] = [
    include_str!("../sql/remote/tombstone_imap.sql"),
    include_str!("../sql/remote/tombstone_pop3.sql"),
    include_str!("../sql/remote/tombstone_graph.sql"),
    include_str!("../sql/remote/tombstone_jmap.sql"),
];
const FORGET_OF: [&str; 4] = [
    include_str!("../sql/remote/forget_of_imap.sql"),
    include_str!("../sql/remote/forget_of_pop3.sql"),
    include_str!("../sql/remote/forget_of_graph.sql"),
    include_str!("../sql/remote/forget_of_jmap.sql"),
];
const SETTLE_DONE: [&str; 4] = [
    include_str!("../sql/remote/settle_done_imap.sql"),
    include_str!("../sql/remote/settle_done_pop3.sql"),
    include_str!("../sql/remote/settle_done_graph.sql"),
    include_str!("../sql/remote/settle_done_jmap.sql"),
];
const SETTLE_REFUSED: [&str; 4] = [
    include_str!("../sql/remote/settle_refused_imap.sql"),
    include_str!("../sql/remote/settle_refused_pop3.sql"),
    include_str!("../sql/remote/settle_refused_graph.sql"),
    include_str!("../sql/remote/settle_refused_jmap.sql"),
];
const DESTROYED_BY: [&str; 4] = [
    include_str!("../sql/remote/destroyed_by_imap.sql"),
    include_str!("../sql/remote/destroyed_by_pop3.sql"),
    include_str!("../sql/remote/destroyed_by_graph.sql"),
    include_str!("../sql/remote/destroyed_by_jmap.sql"),
];
/// One folder's rows (IMAP, Graph) or one account's (POP3, JMAP).
const DROP_ROWS: [&str; 4] = [
    include_str!("../sql/remote/drop_rows_imap.sql"),
    include_str!("../sql/remote/drop_rows_pop3.sql"),
    include_str!("../sql/remote/drop_rows_graph.sql"),
    include_str!("../sql/remote/drop_rows_jmap.sql"),
];
const DROP_UNREADABLE: [&str; 4] = [
    include_str!("../sql/remote/drop_unreadable_imap.sql"),
    include_str!("../sql/remote/drop_unreadable_pop3.sql"),
    include_str!("../sql/remote/drop_unreadable_graph.sql"),
    include_str!("../sql/remote/drop_unreadable_jmap.sql"),
];

/// What an account leaves in the tables of the server's addresses, each statement bound to the
/// account: the addresses of every protocol, the records of what could not be parsed, the
/// messages waiting to be found, and the sync cursors.
const FORGET_ACCOUNT: [&str; 10] = [
    include_str!("../sql/remote/forget_account_imap.sql"),
    include_str!("../sql/remote/forget_account_pop3.sql"),
    include_str!("../sql/remote/forget_account_graph.sql"),
    include_str!("../sql/remote/forget_account_jmap.sql"),
    include_str!("../sql/remote/forget_account_unreadable_imap.sql"),
    include_str!("../sql/remote/forget_account_unreadable_pop3.sql"),
    include_str!("../sql/remote/forget_account_unreadable_graph.sql"),
    include_str!("../sql/remote/forget_account_unreadable_jmap.sql"),
    include_str!("../sql/remote/forget_account_unplaced.sql"),
    include_str!("../sql/remote/forget_account_sync_state.sql"),
];
const PLACING_FOLDERS: &str = include_str!("../sql/remote/placing_folders.sql");

const HOLD_THRID: &str = include_str!("../sql/remote/hold_thrid_imap.sql");
const IS_ADDRESSED: &str = include_str!("../sql/remote/is_addressed.sql");
const SERVER_SIZE_OF: &str = include_str!("../sql/remote/server_size_of.sql");

// The mailbox statements start with the same table of what a mailbox holds.
const HELD_IN: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/held_in.sql")
);
const KNOWN_IN: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/known_in.sql")
);
const MESSAGES_IN: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/messages_in.sql")
);
const UNFETCHED_IN: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/unfetched_in.sql")
);
const COPIES_HELD_BEFORE: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/copies_held_before.sql")
);
const COPIES_DELETED_HERE: &str = concat!(
    include_str!("../sql/remote/in_mailbox.sql"),
    include_str!("../sql/remote/copies_deleted_here.sql")
);

/// A row of the address tables, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The message the address maps to; none for a tombstone and for an address known before its
    /// message.
    pub message: Option<MessageId>,
    /// The thread id the server gave the message there (Gmail's `X-GM-THRID`), IMAP only.
    pub thread_id: Option<String>,
    /// The queued deletion this address waits on.
    pub deleting: Option<OutboxId>,
    /// Whether the message was deleted here and the server has not dropped it yet.
    pub tombstone: bool,
}

/// An address as the table keys it: IMAP by folder row, so a rename keeps it.
enum Key {
    Imap {
        folder: i64,
        uidvalidity: i64,
        uid: i64,
    },
    Pop {
        account: String,
        uidl: String,
    },
    Graph {
        account: String,
        folder: i64,
        id: String,
    },
    Jmap {
        account: String,
        email_id: String,
    },
}

impl Key {
    /// The statements of this address's protocol.
    fn statements(&self) -> &'static Statements {
        match self {
            Key::Imap { .. } => &IMAP,
            Key::Pop { .. } => &POP3,
            Key::Graph { .. } => &GRAPH,
            Key::Jmap { .. } => &JMAP,
        }
    }

    /// Binds the columns of the key, in the order every statement of its protocol takes them.
    fn bind(&self, query: Statement) -> Statement {
        match self {
            Key::Imap {
                folder,
                uidvalidity,
                uid,
            } => query.bind(*folder).bind(*uidvalidity).bind(*uid),
            Key::Pop { account, uidl } => query.bind(account.clone()).bind(uidl.clone()),
            Key::Graph {
                account,
                folder,
                id,
            } => query.bind(account.clone()).bind(*folder).bind(id.clone()),
            Key::Jmap { account, email_id } => query.bind(account.clone()).bind(email_id.clone()),
        }
    }

    /// Whether `other` is an address of the same protocol.
    fn same_protocol(&self, other: &Key) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// The key of `remote` on `account`. None when its folder is not stored.
async fn key_of(
    reads: &mut impl Reads,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Option<Key>, StoreError> {
    Ok(match remote {
        RemoteRef::Imap {
            mailbox,
            uidvalidity,
            uid,
        } => folder::id_of(reads, account, mailbox)
            .await?
            .map(|folder| Key::Imap {
                folder,
                uidvalidity: codec::uint_of(*uidvalidity),
                uid: codec::uint_of(*uid),
            }),
        RemoteRef::Pop { uidl } => Some(Key::Pop {
            account: account.as_str().to_owned(),
            uidl: uidl.clone(),
        }),
        RemoteRef::Graph { mailbox, id } => {
            folder::id_of(reads, account, mailbox)
                .await?
                .map(|folder| Key::Graph {
                    account: account.as_str().to_owned(),
                    folder,
                    id: id.clone(),
                })
        }
        RemoteRef::Jmap { email_id } => Some(Key::Jmap {
            account: account.as_str().to_owned(),
            email_id: email_id.as_str().to_owned(),
        }),
    })
}

/// Like [`key_of`], for a write that cannot go on without the folder.
async fn key_for_write(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Key, StoreError> {
    key_of(write, account, remote)
        .await?
        .ok_or(StoreError::NotFound { what: "folder" })
}

/// The mailbox an address is held under: its folder's path, `INBOX` for POP3, [`JMAP_ALL`] for JMAP.
pub fn mailbox_of(remote: &RemoteRef) -> &str {
    match remote {
        RemoteRef::Imap { mailbox, .. } | RemoteRef::Graph { mailbox, .. } => mailbox,
        RemoteRef::Pop { .. } => "INBOX",
        RemoteRef::Jmap { .. } => JMAP_ALL,
    }
}

fn address_of(row: &SqliteRow) -> Result<Address, StoreError> {
    Ok(Address {
        message: row
            .try_get::<Option<Vec<u8>>, _>("message")?
            .map(|bytes| message::message_id(&bytes))
            .transpose()?,
        thread_id: row.try_get("thrid")?,
        deleting: row
            .try_get::<Option<i64>, _>("deleting")?
            .map(OutboxId::from_i64),
        tombstone: row.try_get("gone")?,
    })
}

/// An address out of a row of the statements that name their columns alike (see
/// [`codec::remote_from`]).
pub(crate) fn remote_of(row: &SqliteRow) -> Result<RemoteRef, StoreError> {
    codec::remote_from(
        &row.try_get::<String, _>("protocol")?,
        row.try_get("path")?,
        row.try_get("uidvalidity")?,
        row.try_get("uid")?,
        row.try_get("token")?,
    )
    .map_err(unreadable("server address"))
}

fn remotes_of(rows: &[SqliteRow]) -> Result<Vec<RemoteRef>, StoreError> {
    rows.iter().map(remote_of).collect()
}

// ---- reading

/// The row at `remote`, if there is one: a live address, a tombstone, or one held for its thread id.
pub async fn get(
    reads: &mut impl Reads,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Option<Address>, StoreError> {
    let Some(key) = key_of(reads, account, remote).await? else {
        return Ok(None);
    };
    let row = key
        .bind(sqlx::query(key.statements().get))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(address_of).transpose()
}

/// The message `remote` addresses, if it addresses one.
pub async fn message_of(
    reads: &mut impl Reads,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Option<MessageId>, StoreError> {
    Ok(get(reads, account, remote)
        .await?
        .and_then(|address| address.message))
}

/// Which of `remotes` address a message of `account`, each with it.
pub async fn held_at(
    reads: &mut impl Reads,
    account: &AccountId,
    remotes: &[RemoteRef],
) -> Result<Vec<(RemoteRef, MessageId)>, StoreError> {
    let mut held = Vec::new();
    for remote in remotes {
        if let Some(message) = message_of(reads, account, remote).await? {
            held.push((remote.clone(), message));
        }
    }
    Ok(held)
}

/// The thread id the server gave the message at `remote`, if it gave one.
pub async fn thread_id_of(
    reads: &mut impl Reads,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Option<String>, StoreError> {
    Ok(get(reads, account, remote)
        .await?
        .and_then(|address| address.thread_id))
}

/// Every address `message` has, in a stable order: several is normal (a Gmail message marked read
/// must be marked in `INBOX` and in `All Mail`).
pub async fn addresses_of(
    reads: &mut impl Reads,
    message: MessageId,
) -> Result<Vec<RemoteRef>, StoreError> {
    let mut found = Vec::new();
    for sql in ADDRESSES_OF {
        let rows = sqlx::query(sql)
            .bind(codec::id_blob(message.as_uuid()))
            .fetch_all(reads.connection())
            .await?;
        found.extend(remotes_of(&rows)?);
    }
    Ok(found)
}

/// Every address of each of `messages`, each with its message.
pub async fn addresses_of_each(
    reads: &mut impl Reads,
    messages: &[MessageId],
) -> Result<Vec<(MessageId, RemoteRef)>, StoreError> {
    let mut found = Vec::new();
    for message in messages {
        for remote in addresses_of(reads, *message).await? {
            found.push((*message, remote));
        }
    }
    Ok(found)
}

/// The addresses in `mailbox` of those of `messages` that have one there, each with its message.
pub async fn addresses_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    messages: &[MessageId],
) -> Result<Vec<(MessageId, RemoteRef)>, StoreError> {
    let mut found = addresses_of_each(reads, messages).await?;
    found.retain(|(_, remote)| mailbox_of(remote) == mailbox.path);
    Ok(found)
}

/// Whether `message` has an address on a server.
pub async fn is_addressed(reads: &mut impl Reads, message: MessageId) -> Result<bool, StoreError> {
    Ok(sqlx::query(IS_ADDRESSED)
        .bind(codec::id_blob(message.as_uuid()))
        .fetch_one(reads.connection())
        .await?
        .try_get::<bool, _>("addressed")?)
}

/// Every address held in `mailbox`, tombstones included: what a sync must not mistake for new mail.
///
/// An address known before its message ([`hold_thread_id`]) is not held: its message is still to
/// be fetched. [`known_in`] has those too.
pub async fn held_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Vec<RemoteRef>, StoreError> {
    addresses(reads, HELD_IN, mailbox).await
}

/// Every address with a row in `mailbox`, held or not: what the server is asked about to learn
/// which of them it has dropped.
pub async fn known_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Vec<RemoteRef>, StoreError> {
    addresses(reads, KNOWN_IN, mailbox).await
}

async fn addresses(
    reads: &mut impl Reads,
    statement: &'static str,
    mailbox: &MailboxRef,
) -> Result<Vec<RemoteRef>, StoreError> {
    let rows = sqlx::query(statement)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .fetch_all(reads.connection())
        .await?;
    remotes_of(&rows)
}

/// The messages addressed in `mailbox`, each once.
pub async fn messages_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Vec<MessageId>, StoreError> {
    let rows = sqlx::query(MESSAGES_IN)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .fetch_all(reads.connection())
        .await?;
    let mut messages = rows
        .iter()
        .map(|row| message::message_id(&row.try_get::<Vec<u8>, _>("message")?))
        .collect::<Result<Vec<_>, _>>()?;
    messages.sort_by_key(|id| *id.as_uuid());
    Ok(messages)
}

/// The address in `mailbox` of each message held by its headers only, newest first, one per
/// message, dated `since` or later where it is given, at most `limit`.
pub async fn unfetched_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    since: Option<Timestamp>,
    limit: u32,
) -> Result<Vec<RemoteRef>, StoreError> {
    let rows = sqlx::query(UNFETCHED_IN)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .bind(i64::from(limit))
        .bind(since.map(codec::millis))
        .fetch_all(reads.connection())
        .await?;
    remotes_of(&rows)
}

/// The addresses in `mailbox` of messages held here in full and both dated and stored before
/// `before`, oldest first, at most `limit`. A message is as old as the later of the two, so a late
/// or forged `Date` does not make it old.
pub async fn copies_held_before(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    before: Timestamp,
    limit: u32,
) -> Result<Vec<RemoteRef>, StoreError> {
    let rows = sqlx::query(COPIES_HELD_BEFORE)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .bind(codec::millis(before))
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?;
    remotes_of(&rows)
}

/// The addresses in `mailbox` of messages deleted here: held in full in the Trash, or tombstones.
/// A message in the Trash never downloaded is not among them, the server's copy being the only one.
pub async fn copies_deleted_here(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    limit: u32,
) -> Result<Vec<RemoteRef>, StoreError> {
    let rows = sqlx::query(COPIES_DELETED_HERE)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .bind(i64::from(limit))
        .bind(mail_domain::MailboxRole::Trash.word())
        .fetch_all(reads.connection())
        .await?;
    remotes_of(&rows)
}

/// The tombstones a queued deletion waits on: where it is sent.
pub async fn destroyed_by(
    reads: &mut impl Reads,
    outbox: OutboxId,
) -> Result<Vec<RemoteRef>, StoreError> {
    let mut found = Vec::new();
    for sql in DESTROYED_BY {
        let rows = sqlx::query(sql)
            .bind(outbox.as_i64())
            .fetch_all(reads.connection())
            .await?;
        found.extend(remotes_of(&rows)?);
    }
    Ok(found)
}

/// The server's size of the message at each of `remotes` that has one held.
pub async fn server_sizes_at(
    reads: &mut impl Reads,
    account: &AccountId,
    remotes: &[RemoteRef],
) -> Result<Vec<(RemoteRef, u64)>, StoreError> {
    let mut sizes = Vec::new();
    for (remote, message) in held_at(reads, account, remotes).await? {
        let size = sqlx::query_scalar::<_, Option<i64>>(SERVER_SIZE_OF)
            .bind(codec::id_blob(message.as_uuid()))
            .fetch_optional(reads.connection())
            .await?
            .flatten();
        if let Some(size) = size {
            sizes.push((
                remote,
                codec::count_of(size).map_err(unreadable("server size"))?,
            ));
        }
    }
    Ok(sizes)
}

/// Where `message` is on the server as a queued operation on it sees it: gone from here, held at
/// these addresses, or moved by the server to none a sync has found yet.
pub async fn place_of(reads: &mut impl Reads, message: MessageId) -> Result<Place, StoreError> {
    if message::thread_of(reads, message).await?.is_none() {
        return Ok(Place::Gone);
    }
    let found = addresses_of(reads, message).await?;
    if found.is_empty()
        && let Some(waiting) = unplaced::of(reads, message).await?
    {
        return Ok(Place::Unplaced(waiting));
    }
    Ok(Place::At(found))
}

/// What decides where `message` is listed: the mailboxes it has a server address in, the folders
/// the moves and copies still queued for it are taking it to, and whether it is waiting for a
/// sync to find where a move put it. A message that is not held has none of them.
pub async fn placing(reads: &mut impl Reads, message: MessageId) -> Result<Placing, StoreError> {
    let Some(account) = message::account_of(reads, message).await? else {
        return Ok(Placing::default());
    };
    let in_account = |path: String| MailboxRef {
        account: account.clone(),
        path,
    };
    let addresses: Vec<MailboxRef> = addresses_of(reads, message)
        .await?
        .iter()
        .map(|remote| mailbox_of(remote).to_owned())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .map(in_account)
        .collect();
    let queued = sqlx::query(PLACING_FOLDERS)
        .bind(codec::id_blob(message.as_uuid()))
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("kind")?,
                row.try_get::<String, _>("path")?,
            ))
        })
        .collect::<Result<Vec<(String, String)>, StoreError>>()?;
    let (moves, copies): (Vec<_>, Vec<_>) =
        queued.into_iter().partition(|(kind, _)| kind == "file");
    Ok(Placing {
        addresses,
        moving: moves
            .into_iter()
            .map(|(_, path)| in_account(path))
            .collect(),
        copying: copies
            .into_iter()
            .map(|(_, path)| path)
            .collect::<BTreeSet<String>>()
            .into_iter()
            .map(in_account)
            .collect(),
        unplaced: unplaced::is(reads, message).await?,
    })
}

// ---- writing

/// Maps `remote` to `message`. Many addresses to one message is right: it is how one message is in
/// several folders. An address that was a tombstone is not one now, and a message that was waiting
/// to be found has been.
/// [`StoreError::NotFound`] when `remote`'s folder is not stored.
pub async fn put(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
    message: MessageId,
) -> Result<(), StoreError> {
    let key = key_for_write(write, account, remote).await?;
    key.bind(sqlx::query(key.statements().upsert))
        .bind(codec::id_blob(message.as_uuid()))
        .execute(write.connection())
        .await?;
    unplaced::clear(write, message).await?;
    write.touch_account(account.clone());
    Ok(())
}

/// Keeps the thread id the server gave the message at `remote` (IMAP only: any other address says
/// nothing of one). The row is made if the message is not here yet.
/// [`StoreError::NotFound`] when its folder is not stored.
pub async fn hold_thread_id(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
    thread_id: &str,
) -> Result<(), StoreError> {
    if !matches!(remote, RemoteRef::Imap { .. }) {
        return Ok(());
    }
    let Key::Imap {
        folder,
        uidvalidity,
        uid,
    } = key_for_write(write, account, remote).await?
    else {
        return Ok(());
    };
    sqlx::query(HOLD_THRID)
        .bind(folder)
        .bind(uidvalidity)
        .bind(uid)
        .bind(thread_id)
        .execute(write.connection())
        .await?;
    write.touch_account(account.clone());
    Ok(())
}

/// Drops the row at `remote`, with the thread id and tombstone it carries: the server no longer
/// lists it. The message it addressed, if it did; whether it has another address is
/// [`is_addressed`]'s to say.
pub async fn forget(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<Option<MessageId>, StoreError> {
    let Some(key) = key_of(write, account, remote).await? else {
        return Ok(None);
    };
    let row = key
        .bind(sqlx::query(key.statements().get))
        .fetch_optional(write.connection())
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    key.bind(sqlx::query(key.statements().delete))
        .execute(write.connection())
        .await?;
    write.touch_account(account.clone());
    address_of(&row).map(|address| address.message)
}

/// Lets go of `remotes`, copies of messages about to be removed from the server: each message
/// stays, held here alone. A tombstone among them stays, so a message deleted forever is not
/// fetched again while the server still lists it.
pub async fn let_go_of(
    write: &mut Write,
    account: &AccountId,
    remotes: &[RemoteRef],
) -> Result<(), StoreError> {
    for remote in remotes {
        if get(write, account, remote)
            .await?
            .is_some_and(|address| !address.tombstone)
        {
            forget(write, account, remote).await?;
        }
    }
    Ok(())
}

/// Drops every live address of `messages`, before they are deleted: the messages are gone, and
/// nothing deleted for good is here to be sent. Tombstones are kept.
pub(crate) async fn forget_of(
    write: &mut Write,
    account: &AccountId,
    messages: &[MessageId],
) -> Result<(), StoreError> {
    for message in messages {
        for sql in FORGET_OF {
            sqlx::query(sql)
                .bind(codec::id_blob(message.as_uuid()))
                .execute(write.connection())
                .await?;
        }
    }
    write.touch_account(account.clone());
    Ok(())
}

/// Turns every address of `messages` into a tombstone waiting on the queued deletion `outbox`:
/// they are about to be deleted here, and the server has yet to hear of it. Call it before the
/// messages are deleted.
pub(crate) async fn tombstone(
    write: &mut Write,
    account: &AccountId,
    messages: &[MessageId],
    outbox: OutboxId,
) -> Result<(), StoreError> {
    for message in messages {
        for sql in TOMBSTONE {
            sqlx::query(sql)
                .bind(outbox.as_i64())
                .bind(codec::id_blob(message.as_uuid()))
                .execute(write.connection())
                .await?;
        }
    }
    write.touch_account(account.clone());
    Ok(())
}

/// The server answered the deletion queued as `outbox`. Done (or deleted here only, on POP3): its
/// tombstones stay, no longer waiting, until a sync finds the server has dropped them. Refused:
/// they go, so the next sync finds the message where the server still has it.
pub async fn settle(
    write: &mut Write,
    account: &AccountId,
    outbox: OutboxId,
    answered: Answered,
) -> Result<(), StoreError> {
    let statements = match answered {
        Answered::Done => SETTLE_DONE,
        Answered::Refused => SETTLE_REFUSED,
    };
    for sql in statements {
        sqlx::query(sql)
            .bind(outbox.as_i64())
            .execute(write.connection())
            .await?;
    }
    write.touch_account(account.clone());
    Ok(())
}

/// Deletes `messages` from the store, after dealing with their addresses so the order cannot be
/// got wrong: with `outbox`, a deletion the server is still to hear of, every address becomes a
/// tombstone waiting on that entry; without, the addresses go. The messages that were held.
pub async fn delete_messages(
    write: &mut Write,
    account: &AccountId,
    messages: &[MessageId],
    outbox: Option<OutboxId>,
) -> Result<Vec<MessageId>, StoreError> {
    match outbox {
        Some(outbox) => tombstone(write, account, messages, outbox).await?,
        None => forget_of(write, account, messages).await?,
    }
    message::delete(write, messages).await
}

/// The server refused the deletion queued as `outbox`: its tombstones go, so the next sync finds
/// the messages where the server still has them.
pub(crate) async fn refused(write: &mut Write, outbox: OutboxId) -> Result<(), StoreError> {
    for sql in SETTLE_REFUSED {
        sqlx::query(sql)
            .bind(outbox.as_i64())
            .execute(write.connection())
            .await?;
    }
    write.touch(crate::Areas::OUTBOX);
    Ok(())
}

/// A move sent by this client put the message at `from` at `to`: the row moves, with its thread id
/// and any tombstone, and a row a sync already wrote for `to` goes; `to`'s folder is held
/// ([`folder::hold`]) if no listing has brought it yet. Whether there was a row at `from`.
/// [`StoreError::Conflict`] when the two are of different protocols.
pub async fn remap(
    write: &mut Write,
    account: &AccountId,
    from: &RemoteRef,
    to: &RemoteRef,
) -> Result<bool, StoreError> {
    let Some(was) = key_of(write, account, from).await? else {
        return Ok(false);
    };
    folder::hold(write, account, mailbox_of(to)).await?;
    let now = key_for_write(write, account, to).await?;
    if !was.same_protocol(&now) {
        return Err(StoreError::Conflict {
            why: "remap across protocols".to_owned(),
        });
    }
    let moved = was
        .bind(now.bind(sqlx::query(now.statements().remap)))
        .execute(write.connection())
        .await?;
    if moved.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch_account(account.clone());
    Ok(true)
}

/// A copy of the message at `from` was made at `to`: `to` maps to the same message, unless it
/// already maps to one. `to`'s folder is held as [`remap`] holds it.
pub async fn copied(
    write: &mut Write,
    account: &AccountId,
    from: &RemoteRef,
    to: &RemoteRef,
) -> Result<(), StoreError> {
    let Some(message) = message_of(write, account, from).await? else {
        return Ok(());
    };
    if message_of(write, account, to).await?.is_some() {
        return Ok(());
    }
    folder::hold(write, account, mailbox_of(to)).await?;
    put(write, account, to, message).await
}

/// The server moved the message at `remote` and did not say where. The address goes, with its
/// tombstone and thread id; a message left with no address is waiting for a sync to find it, in
/// `into` (the folder the move filed it in) where that is known. Nothing happens if `remote` is
/// not held.
pub async fn unmap(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
    into: Option<&str>,
) -> Result<(), StoreError> {
    let Some(message) = forget(write, account, remote).await? else {
        return Ok(());
    };
    if is_addressed(write, message).await? {
        return Ok(());
    }
    // The folder the move filed it in is held as `remap` holds it, so its syncs count the wait.
    let folder = match into {
        Some(path) => {
            folder::hold(write, account, path).await?;
            folder::id_of(write, account, path).await?
        }
        None => None,
    };
    unplaced::put(write, message, folder).await
}

/// Forgets what the server held of `account`: the address of every message at every protocol,
/// tombstones included, the records of what could not be parsed, the messages waiting to be
/// found, and where each sync had got to. The messages stay.
pub async fn forget_account(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    for sql in FORGET_ACCOUNT {
        sqlx::query(sql)
            .bind(account.as_str())
            .execute(write.connection())
            .await?;
    }
    write.touch_account(account.clone());
    Ok(())
}

/// The server's UIDVALIDITY for the folder at `path` changed: none of its UIDs means what it did.
/// Every address in it goes, tombstones and thread ids with them; the messages stay.
pub async fn reset_folder(
    write: &mut Write,
    account: &AccountId,
    path: &str,
) -> Result<(), StoreError> {
    drop_rows(write, account, path, false).await?;
    write.touch_account(account.clone());
    Ok(())
}

/// The server confirmed the folder at `path` is gone: its addresses, cursor and unreadable
/// records go. The messages that were nowhere else are returned, for the caller to delete.
pub async fn drop_folder(
    write: &mut Write,
    account: &AccountId,
    path: &str,
) -> Result<Vec<MessageId>, StoreError> {
    let mailbox = MailboxRef {
        account: account.clone(),
        path: path.to_owned(),
    };
    let held = messages_in(write, &mailbox).await?;
    drop_rows(write, account, path, true).await?;
    crate::sync::forget(write, &mailbox).await?;
    let mut orphans = Vec::new();
    for message in held {
        if !is_addressed(write, message).await? {
            orphans.push(message);
        }
    }
    write.touch_account(account.clone());
    Ok(orphans)
}

/// Deletes the rows under a path: the folder's IMAP and Graph rows, and with `whole` also the
/// unreadable records and, for the paths that name them, the account's POP3 or JMAP rows.
async fn drop_rows(
    write: &mut Write,
    account: &AccountId,
    path: &str,
    whole: bool,
) -> Result<(), StoreError> {
    if let Some(folder) = folder::id_of(write, account, path).await? {
        for index in [0, 2] {
            sqlx::query(DROP_ROWS[index])
                .bind(folder)
                .execute(write.connection())
                .await?;
            if whole {
                sqlx::query(DROP_UNREADABLE[index])
                    .bind(folder)
                    .execute(write.connection())
                    .await?;
            }
        }
    }
    if whole {
        for (index, name) in [(1, "INBOX"), (3, JMAP_ALL)] {
            if path == name {
                sqlx::query(DROP_ROWS[index])
                    .bind(account.as_str())
                    .execute(write.connection())
                    .await?;
                sqlx::query(DROP_UNREADABLE[index])
                    .bind(account.as_str())
                    .execute(write.connection())
                    .await?;
            }
        }
    }
    Ok(())
}
