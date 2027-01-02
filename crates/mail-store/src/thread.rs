//! Threads: the table `thread`, which holds the person's state of a conversation beside the
//! aggregates of its messages, and `thread_role` and `thread_label`, the places and labels it is
//! in.
//!
//! The aggregates are not written here by hand: the message write functions recompute a thread's
//! row ([`refresh`]) in the transaction that changed its messages, once for each thread the
//! change touched. What this module writes is the person's own: snooze, pin, mute and follow-up.
//! What it reads is the list: a page of rows in the order a list offers, the counts, a thread
//! opened with its messages.

use std::collections::HashMap;

use jiff::Timestamp;
use mail_domain::{
    AccountId, Address, FollowUp, Hue, LabelId, MailboxRole, MailboxSet, MessageId, Mute, Pin,
    ReadState, ReplyMarks, Snooze, Star, ThreadId, ThreadSummary,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, Word, unreadable};
use crate::in_list;
use crate::message::{self, Stored};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

mod list;
mod refresh;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use list::page_builder;
pub use list::{
    ListQuery, Place, Scope, ThreadOrder, count, page, unread_by_label, unread_by_role,
};
pub(crate) use list::{few_members, push_scope};
pub(crate) use refresh::ensure_all;
pub use refresh::refresh;

pub(crate) const ROW_HEAD: &str = include_str!("../sql/thread/row_head.sql");
const EXISTS: &str = include_str!("../sql/thread/exists.sql");
const SET_SNOOZE: &str = include_str!("../sql/thread/set_snooze.sql");
const SET_PIN: &str = include_str!("../sql/thread/set_pin.sql");
const SET_MUTE: &str = include_str!("../sql/thread/set_mute.sql");
const SET_FOLLOW_UP: &str = include_str!("../sql/thread/set_follow_up.sql");
const SNOOZED_DUE: &str = include_str!("../sql/thread/snoozed_due.sql");
const UNSAID_WAKES: &str = include_str!("../sql/thread/unsaid_wakes.sql");
const SET_WAKE_SAID: &str = include_str!("../sql/thread/set_wake_said.sql");

/// A thread as the list shows it: the person's state and the aggregates of its messages, with
/// what the newest message says for the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub id: ThreadId,
    pub account: AccountId,
    /// The oldest message's subject, reply prefixes intact.
    pub subject: String,
    /// The newest message's subject as threading compares subjects.
    pub sort_subject: String,
    /// The newest message's sender as a row names it, lowercased; empty for none.
    pub sort_sender: String,
    /// The newest message's sender, if it names one.
    pub from: Option<Address>,
    /// The first 512 bytes of the newest message's text, from which a row's snippet is made;
    /// `None` while it is held by its headers.
    pub preview: Option<String>,
    pub last_date: Timestamp,
    pub message_count: u32,
    pub unread_count: u32,
    pub starred_count: u32,
    /// The files attached across messages, not the images a body embeds.
    pub attached_count: u32,
    pub newest: MessageId,
    pub oldest: MessageId,
    /// The newest message's bytes.
    pub size: u64,
    /// The flag colour of the newest starred message, red when none is starred.
    pub flag: Hue,
    /// The reply marks of the newest message that has any.
    pub marks: ReplyMarks,
    /// The roles the thread has a message in.
    pub mailboxes: MailboxSet,
    /// The labels the thread has a message with, by id.
    pub labels: Vec<LabelId>,
    pub snooze: Snooze,
    pub pin: Pin,
    pub mute: Mute,
    pub follow_up: FollowUp,
}

impl ThreadRow {
    /// Unread if any message is.
    pub fn read(&self) -> ReadState {
        if self.unread_count > 0 {
            ReadState::Unread
        } else {
            ReadState::Read
        }
    }

    /// Starred if any message is.
    pub fn star(&self) -> Star {
        if self.starred_count > 0 {
            Star::Starred
        } else {
            Star::Unstarred
        }
    }

    /// The row as the summary the window shows, with the parts a row does not hold: the snippet
    /// made from [`ThreadRow::preview`] by the domain's own rule, and the people of [`people`].
    pub fn summary(self, people: People) -> ThreadSummary {
        ThreadSummary {
            read: self.read(),
            star: self.star(),
            id: self.id,
            account: self.account,
            subject: self.subject,
            snippet: mail_domain::message::snippet_of(self.preview.as_deref()),
            from: self.from,
            participants: people.participants,
            recipients: people.recipients,
            last_date: self.last_date,
            message_count: self.message_count,
            flag: self.flag,
            marks: self.marks,
            mailboxes: self.mailboxes,
            labels: self.labels,
            attachments: mail_domain::Attachments::of(self.attached_count),
            snooze: self.snooze,
            pin: self.pin,
            mute: self.mute,
            follow_up: self.follow_up,
        }
    }
}

/// Who a thread's messages are from and to, as a row shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct People {
    /// Everyone who appeared as a sender, oldest first, once each: the first spelling stands.
    pub participants: Vec<Address>,
    /// Everyone on a `To` or `Cc` line, oldest first, once each. Never a `Bcc`.
    pub recipients: Vec<Address>,
}

/// A thread with its messages, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub thread: ThreadRow,
    pub messages: Vec<Stored>,
}

/// The thread with this id, if there is one.
pub async fn get(reads: &mut impl Reads, id: ThreadId) -> Result<Option<ThreadRow>, StoreError> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(ROW_HEAD);
    query
        .push(" WHERE t.id = ")
        .push_bind(codec::id_blob(id.as_uuid()));
    let row = query.build().fetch_optional(reads.connection()).await?;
    row.as_ref().map(row_of).transpose()
}

/// The threads with these ids, in the order asked; an id that names no thread is left out.
pub async fn get_many(
    reads: &mut impl Reads,
    ids: &[ThreadId],
) -> Result<Vec<ThreadRow>, StoreError> {
    let mut found: HashMap<ThreadId, ThreadRow> =
        in_list::rows(reads, &format!("{ROW_HEAD} WHERE t.id IN ("), ids, ")")
            .await?
            .iter()
            .map(|row| row_of(row).map(|row| (row.id, row)))
            .collect::<Result<_, _>>()?;
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// How many rows one multi-row `INSERT` holds. The widest row, a message's, binds 21 values, so
/// a statement binds at most 10,500, under SQLite's limit of 32,766 bound parameters.
pub(crate) const INSERT_ROWS: usize = 500;

/// Whether a thread with this id exists.
pub async fn exists(reads: &mut impl Reads, id: ThreadId) -> Result<bool, StoreError> {
    let row = sqlx::query(EXISTS)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    Ok(row.is_some())
}

/// A thread opened: its row and its messages, oldest first. `None` when there is no such thread.
pub async fn open(reads: &mut impl Reads, id: ThreadId) -> Result<Option<Open>, StoreError> {
    let Some(thread) = get(reads, id).await? else {
        return Ok(None);
    };
    let messages = message::of_thread(reads, id).await?;
    Ok(Some(Open { thread, messages }))
}

/// The threads with a reminder, soonest due first.
pub async fn follow_ups(reads: &mut impl Reads) -> Result<Vec<ThreadRow>, StoreError> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(ROW_HEAD);
    query.push(" WHERE t.follow_up_at IS NOT NULL ORDER BY t.follow_up_at, t.id");
    let rows = query.build().fetch_all(reads.connection()).await?;
    rows.iter().map(row_of).collect()
}

/// The threads with a pin, in the order the person gave them.
pub async fn pinned(
    reads: &mut impl Reads,
    account: Option<&AccountId>,
) -> Result<Vec<ThreadRow>, StoreError> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(ROW_HEAD);
    query.push(" WHERE t.pin_rank IS NOT NULL");
    if let Some(account) = account {
        query
            .push(" AND t.account = ")
            .push_bind(account.as_str().to_owned());
    }
    query.push(" ORDER BY t.pin_rank, t.last_date DESC, t.id DESC");
    let rows = query.build().fetch_all(reads.connection()).await?;
    rows.iter().map(row_of).collect()
}

/// The threads whose snooze has ended by `now`, soonest first.
pub async fn snoozed_due(
    reads: &mut impl Reads,
    now: Timestamp,
) -> Result<Vec<ThreadId>, StoreError> {
    let rows = sqlx::query(SNOOZED_DUE)
        .bind(codec::millis(now))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| thread_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// The threads whose snooze has ended by `now` and whose ending nobody has claimed to say
/// ([`set_wake_said`]), soonest first.
pub async fn unsaid_wakes(
    reads: &mut impl Reads,
    now: Timestamp,
) -> Result<Vec<ThreadId>, StoreError> {
    let rows = sqlx::query(UNSAID_WAKES)
        .bind(codec::millis(now))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| thread_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// Claims the ending of a thread's snooze as said. A snooze set again to another time is
/// unclaimed. Nothing a person is shown changes.
pub async fn set_wake_said(write: &mut Write, thread: ThreadId) -> Result<(), StoreError> {
    sqlx::query(SET_WAKE_SAID)
        .bind(codec::id_blob(thread.as_uuid()))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The senders and recipients of these threads' messages, for the rows of a page. A thread with
/// no message to name anyone has no entry.
pub async fn people(
    reads: &mut impl Reads,
    threads: &[ThreadId],
) -> Result<HashMap<ThreadId, People>, StoreError> {
    let senders = in_list::rows(
        reads,
        "SELECT thread, from_name AS name, from_email AS email FROM message \
         WHERE from_email IS NOT NULL AND thread IN (",
        threads,
        ") ORDER BY thread, date, id",
    )
    .await?;
    let recipients = in_list::rows(
        reads,
        "SELECT m.thread AS thread, a.name AS name, a.email AS email \
         FROM message m JOIN message_address a ON a.message = m.id \
         WHERE a.kind IN ('to', 'cc') AND m.thread IN (",
        threads,
        ") ORDER BY m.thread, m.date, m.id, CASE a.kind WHEN 'to' THEN 0 ELSE 1 END, a.position",
    )
    .await?;
    let named = senders.iter().try_fold(
        HashMap::<ThreadId, People>::new(),
        |mut out, row| -> Result<_, StoreError> {
            let thread = thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
            let from =
                codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
                    .map_err(unreadable("sender"))?;
            let people = out.entry(thread).or_default();
            if !people
                .participants
                .iter()
                .any(|seen| seen.email == from.email)
            {
                people.participants.push(from);
            }
            Ok(out)
        },
    )?;
    recipients
        .iter()
        .try_fold(named, |mut out, row| -> Result<_, StoreError> {
            let thread = thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
            let to = codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
                .map_err(unreadable("recipient"))?;
            let people = out.entry(thread).or_default();
            if !people.recipients.iter().any(|seen| seen.email == to.email) {
                people.recipients.push(to);
            }
            Ok(out)
        })
}

/// Snoozes a thread until a time, or wakes it with [`Snooze::Inactive`].
/// [`StoreError::NotFound`] when there is no such thread.
pub async fn set_snooze(
    write: &mut Write,
    thread: ThreadId,
    snooze: Snooze,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_SNOOZE)
        .bind(codec::snoozed_until(snooze))
        .bind(codec::id_blob(thread.as_uuid()))
        .execute(write.connection())
        .await?;
    changed(done, write, thread)
}

/// Pins a thread at a rank, or lets it go with [`Pin::Unpinned`].
/// [`StoreError::NotFound`] when there is no such thread.
pub async fn set_pin(write: &mut Write, thread: ThreadId, pin: Pin) -> Result<(), StoreError> {
    let done = sqlx::query(SET_PIN)
        .bind(codec::pin_rank(pin))
        .bind(codec::id_blob(thread.as_uuid()))
        .execute(write.connection())
        .await?;
    changed(done, write, thread)
}

/// Mutes or unmutes a thread. [`StoreError::NotFound`] when there is no such thread.
pub async fn set_mute(write: &mut Write, thread: ThreadId, mute: Mute) -> Result<(), StoreError> {
    let done = sqlx::query(SET_MUTE)
        .bind(codec::is_muted(mute))
        .bind(codec::id_blob(thread.as_uuid()))
        .execute(write.connection())
        .await?;
    changed(done, write, thread)
}

/// Sets a thread's reminder, or clears it with [`FollowUp::Inactive`].
/// [`StoreError::NotFound`] when there is no such thread.
pub async fn set_follow_up(
    write: &mut Write,
    thread: ThreadId,
    follow_up: FollowUp,
) -> Result<(), StoreError> {
    let (at, set, returned) = codec::follow_up_columns(follow_up);
    let done = sqlx::query(SET_FOLLOW_UP)
        .bind(at)
        .bind(set)
        .bind(returned)
        .bind(codec::id_blob(thread.as_uuid()))
        .execute(write.connection())
        .await?;
    changed(done, write, thread)
}

/// Touches the thread a statement changed, or says it was not there.
fn changed(
    done: sqlx::sqlite::SqliteQueryResult,
    write: &mut Write,
    thread: ThreadId,
) -> Result<(), StoreError> {
    crate::account::changed(done, "thread")?;
    write.touch_thread(thread);
    Ok(())
}

/// A thread id read back from its bytes.
pub(crate) fn thread_id(bytes: &[u8]) -> Result<ThreadId, StoreError> {
    codec::id_from(bytes)
        .map(ThreadId::from_uuid)
        .map_err(unreadable("thread id"))
}

/// A row of [`ROW_HEAD`] as a [`ThreadRow`].
pub(crate) fn row_of(row: &SqliteRow) -> Result<ThreadRow, StoreError> {
    let what = "thread";
    let count = |name: &str| -> Result<u32, StoreError> {
        let stored = row.try_get::<i64, _>(name)?;
        Ok(u32::try_from(stored).unwrap_or(u32::MAX))
    };
    let mailboxes = row
        .try_get::<Option<String>, _>("roles")?
        .map(|roles| {
            roles
                .split(',')
                .map(MailboxRole::from_word)
                .collect::<Result<MailboxSet, _>>()
        })
        .transpose()
        .map_err(unreadable("thread role"))?
        // A thread with no such rows has none: an empty set is the answer, not a failure.
        .unwrap_or_default();
    let mut labels = row
        .try_get::<Option<String>, _>("labels")?
        .map(|labels| {
            labels
                .split(',')
                .map(|hex| {
                    uuid::Uuid::parse_str(hex)
                        .map(LabelId::from_uuid)
                        .map_err(|_| codec::DecodeError::Word {
                            kind: "label id",
                            word: hex.to_owned(),
                        })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(unreadable("thread label"))?
        // No labels is an empty list, not a failure.
        .unwrap_or_default();
    // The membership rows have no order of their own.
    labels.sort();
    Ok(ThreadRow {
        id: thread_id(&row.try_get::<Vec<u8>, _>("id")?)?,
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        subject: row.try_get("subject")?,
        sort_subject: row.try_get("sort_subject")?,
        sort_sender: row.try_get("sort_sender")?,
        from: codec::sender_from(
            row.try_get("newest_from_name")?,
            row.try_get("newest_from_email")?,
        )
        .map_err(unreadable("thread sender"))?,
        preview: row.try_get("preview")?,
        last_date: codec::instant_from(row.try_get("last_date")?).map_err(unreadable(what))?,
        message_count: count("message_count")?,
        unread_count: count("unread_count")?,
        starred_count: count("starred_count")?,
        attached_count: count("attached_count")?,
        newest: message::message_id(&row.try_get::<Vec<u8>, _>("newest")?)?,
        oldest: message::message_id(&row.try_get::<Vec<u8>, _>("oldest")?)?,
        size: codec::count_of(row.try_get("size")?).map_err(unreadable(what))?,
        flag: row
            .try_get::<Option<String>, _>("flag_hue")?
            .map(|word| Hue::from_word(&word))
            .transpose()
            .map_err(unreadable("thread flag"))?
            // No flag colour means nothing is starred: the default hue is never shown.
            .unwrap_or_default(),
        marks: codec::reply_marks_of(row.try_get("reply_marks")?),
        mailboxes,
        labels,
        snooze: codec::snooze_of(row.try_get("snoozed_until")?).map_err(unreadable(what))?,
        pin: codec::pin_of(row.try_get("pin_rank")?),
        mute: codec::mute_of(row.try_get("muted")?),
        follow_up: codec::follow_up_of(
            row.try_get("follow_up_at")?,
            row.try_get("follow_up_set")?,
            row.try_get("follow_up_returned")?,
        )
        .map_err(unreadable("thread follow-up"))?,
    })
}
