//! Finding messages and threads by what they say, and the reads that are about many messages.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use mail_domain::{
    AccountId, MailboxRef, MailboxRole, MessageId, MessageKey, RfcMessageId, Section, ThreadId,
};
use mail_logic::trust::warnings::Heard;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::message_id;
use crate::codec::{self, Word, unreadable};
use crate::in_list;
use crate::thread::thread_id;
use crate::{Reads, StoreError};

const BY_KEY_RFC: &str = include_str!("../../sql/message/by_key_rfc.sql");
const BY_KEY_GMAIL: &str = include_str!("../../sql/message/by_key_gmail.sql");
const BY_KEY_SYNTHETIC: &str = include_str!("../../sql/message/by_key_synthetic.sql");
const BY_RFC_ID: &str = include_str!("../../sql/message/by_rfc_id.sql");
const THREAD_BY_PROVIDER: &str = include_str!("../../sql/message/thread_by_provider.sql");
const UNFETCHED: &str = include_str!("../../sql/message/unfetched.sql");
const OFFLINE_MESSAGES: &str = include_str!("../../sql/message/offline_messages.sql");
const OFFLINE_PARTS: &str = include_str!("../../sql/message/offline_parts.sql");
const BINNED: &str = include_str!("../../sql/message/binned.sql");
const SENDERS: &str = include_str!("../../sql/message/senders.sql");
const WRITTEN_TO: &str = include_str!("../../sql/message/written_to.sql");
const HEARD: &str = include_str!("../../sql/message/heard.sql");
const IDS_OF_THREAD: &str = include_str!("../../sql/message/ids_of_thread.sql");
// The mailbox statements start with the same table of what a mailbox holds.
const REMOTE_PARTS_IN: &str = concat!(
    include_str!("../../sql/remote/in_mailbox.sql"),
    include_str!("../../sql/message/remote_parts_in.sql")
);

/// The ids of the messages of a thread, oldest first, ties by id: [`super::of_thread`]'s order,
/// without reading the messages.
pub async fn ids_of_thread(
    reads: &mut impl Reads,
    thread: ThreadId,
) -> Result<Vec<MessageId>, StoreError> {
    let rows = sqlx::query(IDS_OF_THREAD)
        .bind(codec::id_blob(thread.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// A part of a message that is still on the server: which one, and how large the server says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePart {
    pub message: MessageId,
    pub section: Section,
    pub size: u64,
}

/// The parts still on the server of the messages held in `mailbox`, at most `limit`, smallest
/// first and the newest message's first among equals: what a pass that fetches attachments ahead
/// of being asked works through, so the largest come last. A message held in no address of the mailbox has none listed, nor a message whose
/// parts are all here.
pub async fn remote_parts_in(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    limit: u32,
) -> Result<Vec<RemotePart>, StoreError> {
    let what = "remote part";
    let rows = sqlx::query(REMOTE_PARTS_IN)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            Ok(RemotePart {
                message: message_id(&row.try_get::<Vec<u8>, _>("message")?)?,
                section: codec::section_from(&row.try_get::<String, _>("section")?)
                    .map_err(unreadable(what))?,
                size: codec::count_of(row.try_get("size")?).map_err(unreadable(what))?,
            })
        })
        .collect()
}

/// A held message found by its key: where it is and how much of it is held.
pub(super) struct Held {
    pub id: MessageId,
    pub thread: ThreadId,
    pub role: MailboxRole,
    pub headers_only: bool,
}

/// The message of `account` with this dedup key, if it holds one.
pub(super) async fn held_by_key(
    reads: &mut impl Reads,
    account: &AccountId,
    key: &MessageKey,
) -> Result<Option<Held>, StoreError> {
    let (rfc, gmail, synthetic) = codec::key_columns(key);
    let query = match key {
        MessageKey::Rfc(_) => sqlx::query(BY_KEY_RFC).bind(account.as_str()).bind(rfc),
        MessageKey::Gmail(_) => sqlx::query(BY_KEY_GMAIL).bind(account.as_str()).bind(gmail),
        MessageKey::Synthetic(_) => sqlx::query(BY_KEY_SYNTHETIC)
            .bind(account.as_str())
            .bind(synthetic),
    };
    let Some(row) = query.fetch_optional(reads.connection()).await? else {
        return Ok(None);
    };
    Ok(Some(Held {
        id: message_id(&row.try_get::<Vec<u8>, _>("id")?)?,
        thread: thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
        role: MailboxRole::from_word(&row.try_get::<String, _>("role")?)
            .map_err(unreadable("message"))?,
        headers_only: row.try_get("headers_only")?,
    }))
}

/// The message of `account` with this dedup key, if it holds one.
pub async fn by_key(
    reads: &mut impl Reads,
    account: &AccountId,
    key: &MessageKey,
) -> Result<Option<MessageId>, StoreError> {
    Ok(held_by_key(reads, account, key).await?.map(|held| held.id))
}

/// Whether `account` already holds a message with this dedup key.
pub async fn holds(
    reads: &mut impl Reads,
    account: &AccountId,
    key: &MessageKey,
) -> Result<bool, StoreError> {
    Ok(held_by_key(reads, account, key).await?.is_some())
}

/// The message of `account` whose own `Message-ID` this is, as the message states it.
pub async fn by_rfc_id(
    reads: &mut impl Reads,
    account: &AccountId,
    id: &RfcMessageId,
) -> Result<Option<MessageId>, StoreError> {
    let row = sqlx::query(BY_RFC_ID)
        .bind(account.as_str())
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .transpose()
}

/// The conversation of the message of `account` with this `Message-ID`.
pub async fn thread_by_rfc_id(
    reads: &mut impl Reads,
    account: &AccountId,
    id: &RfcMessageId,
) -> Result<Option<ThreadId>, StoreError> {
    let row = sqlx::query(BY_RFC_ID)
        .bind(account.as_str())
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| thread_id(&row.try_get::<Vec<u8>, _>("thread")?))
        .transpose()
}

/// The conversations that messages already held belong to, for the ids a batch's threading asks
/// about: the answers [`mail_domain::threading::thread`] is given as what it knows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadsKnown {
    /// A `Message-ID` to the conversation holding it: that of the message with it as its own id,
    /// else that of a message that names it in `References`.
    pub by_rfc_id: HashMap<RfcMessageId, ThreadId>,
    /// A server's thread id to the conversation holding a message the server gave it to.
    pub by_provider: HashMap<String, ThreadId>,
}

/// The conversations of `account` that these `Message-ID`s and these server thread ids belong to.
/// An id nothing held names is left out.
pub async fn threads_known(
    reads: &mut impl Reads,
    account: &AccountId,
    rfc_ids: &[RfcMessageId],
    provider_ids: &[String],
) -> Result<ThreadsKnown, StoreError> {
    let mut known = ThreadsKnown::default();
    let rows = in_list::rows_by(reads, rfc_ids, |chunk| {
        // A message's own id outranks another's mention of it, so rank 0 is read before rank 1.
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT rank, id, thread FROM (\
               SELECT 0 AS rank, m.rfc_message_id AS id, m.thread AS thread FROM message m \
                WHERE m.account = ",
        );
        query.push_bind(account.as_str().to_owned());
        query.push(" AND m.rfc_message_id IN (");
        in_list::push_keys(&mut query, chunk, ")");
        query.push(
            " UNION ALL \
               SELECT 1 AS rank, r.rfc_id AS id, m.thread AS thread FROM message_ref r \
                 JOIN message m ON m.id = r.message \
                WHERE m.account = ",
        );
        query.push_bind(account.as_str().to_owned());
        query.push(" AND r.rfc_id IN (");
        in_list::push_keys(&mut query, chunk, ")");
        query.push(") ORDER BY rank, thread");
        query
    })
    .await?;
    known.by_rfc_id = rows.iter().try_fold(
        HashMap::new(),
        |mut by_rfc_id, row| -> Result<_, StoreError> {
            let id = codec::rfc_from(&row.try_get::<String, _>("id")?)
                .map_err(unreadable("message reference"))?;
            let thread = thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
            by_rfc_id.entry(id).or_insert(thread);
            Ok(by_rfc_id)
        },
    )?;
    for id in provider_ids {
        let row = sqlx::query(THREAD_BY_PROVIDER)
            .bind(id)
            .bind(account.as_str())
            .fetch_optional(reads.connection())
            .await?;
        if let Some(row) = row {
            known.by_provider.insert(
                id.clone(),
                thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
            );
        }
    }
    Ok(known)
}

/// The messages of `account` held by their headers only, newest first, at most `limit`, and
/// dated `since` or later where it is given.
///
/// What a body pass fetches. The addresses to fetch them from are the remote module's.
pub async fn unfetched(
    reads: &mut impl Reads,
    account: &AccountId,
    since: Option<Timestamp>,
    limit: u32,
) -> Result<Vec<MessageId>, StoreError> {
    let rows = sqlx::query(UNFETCHED)
        .bind(account.as_str())
        .bind(since.map(codec::millis))
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// The messages of `threads` held by their headers only, newest first, at most `limit`, each
/// with its thread: what a body pass fetches ahead of the rest, for the conversations in view.
pub async fn unfetched_in_threads(
    reads: &mut impl Reads,
    account: &AccountId,
    threads: &[ThreadId],
    limit: u32,
) -> Result<Vec<(ThreadId, MessageId)>, StoreError> {
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let rows = in_list::rows_by(reads, threads, |chunk| {
        let mut query =
            QueryBuilder::<Sqlite>::new("SELECT id, thread, date FROM message WHERE account = ");
        query.push_bind(account.as_str().to_owned());
        query.push(" AND raw IS NULL AND thread IN (");
        in_list::push_keys(&mut query, chunk, ") ORDER BY date DESC, id DESC LIMIT ");
        query.push_bind(i64::from(limit));
        query
    })
    .await?;
    let mut found: Vec<(i64, ThreadId, MessageId)> = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<i64, _>("date")?,
                thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
                message_id(&row.try_get::<Vec<u8>, _>("id")?)?,
            ))
        })
        .collect::<Result<_, StoreError>>()?;
    // Chunks are each newest first; across them the order is made again, and the cut with it.
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.as_uuid().cmp(a.2.as_uuid())));
    found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(found
        .into_iter()
        .map(|(_, thread, id)| (thread, id))
        .collect())
}

/// How much of one account is held here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Offline {
    /// Every message the account holds, those held by their headers included.
    pub messages: u64,
    /// Those whose body is here and none of whose parts waits on the server: what can be read,
    /// saved and forwarded whole with no connection.
    pub held: u64,
    /// Parts still on the server, across every message.
    pub parts_remote: u64,
    /// Their size by the server's figures.
    pub remote_bytes: u64,
}

/// How much of `account` is held here.
pub async fn offline(reads: &mut impl Reads, account: &AccountId) -> Result<Offline, StoreError> {
    let what = "offline count";
    let messages = sqlx::query(OFFLINE_MESSAGES)
        .bind(account.as_str())
        .fetch_one(reads.connection())
        .await?;
    let parts = sqlx::query(OFFLINE_PARTS)
        .bind(account.as_str())
        .fetch_one(reads.connection())
        .await?;
    Ok(Offline {
        messages: codec::count_of(messages.try_get("messages")?).map_err(unreadable(what))?,
        held: codec::count_of(messages.try_get("held")?).map_err(unreadable(what))?,
        parts_remote: codec::count_of(parts.try_get("parts")?).map_err(unreadable(what))?,
        remote_bytes: codec::count_of(parts.try_get("bytes")?).map_err(unreadable(what))?,
    })
}

/// A message in Trash or Spam, and since when it has been there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binned {
    pub message: MessageId,
    pub thread: ThreadId,
    pub account: AccountId,
    pub role: MailboxRole,
    pub since: Timestamp,
    /// Whether the person asked for it to be erased soon.
    pub soon: bool,
}

/// Every message in Trash or Spam, longest there first.
pub async fn binned(reads: &mut impl Reads) -> Result<Vec<Binned>, StoreError> {
    let what = "binned message";
    let rows = sqlx::query(BINNED).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| {
            Ok(Binned {
                message: message_id(&row.try_get::<Vec<u8>, _>("id")?)?,
                thread: thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
                account: codec::account_from(&row.try_get::<String, _>("account")?)
                    .map_err(unreadable(what))?,
                role: MailboxRole::from_word(&row.try_get::<String, _>("role")?)
                    .map_err(unreadable(what))?,
                since: codec::instant_from(row.try_get("binned_at")?).map_err(unreadable(what))?,
                soon: row.try_get("binned_soon")?,
            })
        })
        .collect()
}

/// One sender, over every message the store holds from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// Lower-cased, which is how senders are told apart.
    pub email: String,
    /// The name on their newest message, as written.
    pub name: Option<String>,
    /// In how many conversations they have written.
    pub threads: u32,
    /// When their newest message is dated.
    pub last: Timestamp,
    /// Whether any of the user's accounts has written to this address.
    pub replied: bool,
}

/// Every sender over every message held, with whether the person has written to them.
pub async fn senders(reads: &mut impl Reads) -> Result<Vec<Sender>, StoreError> {
    let what = "sender";
    let written: std::collections::HashSet<String> = sqlx::query(WRITTEN_TO)
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| row.try_get::<String, _>(0))
        .collect::<Result<_, _>>()?;
    let rows = sqlx::query(SENDERS).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| {
            let email: String = row.try_get("email")?;
            Ok(Sender {
                replied: written.contains(&email),
                email,
                name: row.try_get("from_name")?,
                threads: u32::try_from(row.try_get::<i64, _>("threads")?).unwrap_or(u32::MAX),
                last: codec::instant_from(row.try_get("last")?).map_err(unreadable(what))?,
            })
        })
        .collect()
}

/// What the messages held outside Spam and Trash say of each address under each name: what the
/// sender warnings judge an imitation against. Read from the index `message_heard` alone, in its
/// order.
pub async fn heard(reads: &mut impl Reads) -> Result<Vec<Heard>, StoreError> {
    let what = "sender";
    let rows = sqlx::query(HEARD).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| {
            let instant = |column: &str| -> Result<Timestamp, StoreError> {
                codec::instant_from(row.try_get(column)?).map_err(unreadable(what))
            };
            Ok(Heard {
                address: row.try_get("from_email")?,
                name: row.try_get("from_name")?,
                messages: u32::try_from(row.try_get::<i64, _>("messages")?).unwrap_or(u32::MAX),
                first: instant("first")?,
                last: instant("last")?,
            })
        })
        .collect()
}

/// Which of `threads` hold a message a search of the server brought here, in their order and
/// each once.
pub async fn found_in(
    reads: &mut impl Reads,
    threads: &[ThreadId],
) -> Result<Vec<ThreadId>, StoreError> {
    let rows = in_list::rows(
        reads,
        "SELECT DISTINCT thread FROM message WHERE found_at IS NOT NULL AND thread IN (",
        threads,
        ")",
    )
    .await?;
    let found: HashSet<ThreadId> = rows
        .iter()
        .map(|row| thread_id(&row.try_get::<Vec<u8>, _>("thread")?))
        .collect::<Result<_, _>>()?;
    let mut seen = HashSet::new();
    Ok(threads
        .iter()
        .filter(|thread| found.contains(thread) && seen.insert(**thread))
        .copied()
        .collect())
}
