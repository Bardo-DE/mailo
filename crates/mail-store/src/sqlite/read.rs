//! Reading threads and messages back out.

use super::SqliteStore;
use super::row::{email, json, time, uuid};
use crate::StoreError;
use mail_domain::{
    Address, Attachment, Attachments, BlobId, Body, FollowUp, Hue, LabelId, MailboxRole,
    MailboxSet, Message, MessageId, MessageKey, Mute, Pin, ReadState, RfcMessageId, Snooze, Star,
    Thread, ThreadId, ThreadSummary,
};
use rusqlite::{Connection, Row, params};
use std::collections::HashMap;

/// The `to`/`cc`/`bcc`/`reply_to` bundle, stored as one JSON column.
#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
pub struct Recipients {
    #[serde(default)]
    pub reply_to: Vec<Address>,
    #[serde(default)]
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    #[serde(default)]
    pub bcc: Vec<Address>,
}

pub const MESSAGE_COLUMNS: &str = "id, thread, account, msg_key, date, from_name, from_email, \
     recipients, subject, in_reply_to, refs, rfc_message_id, read, star, mailbox, body_text, \
     body_raw, attachments, flag";

pub const SUMMARY_COLUMNS: &str = "thread, account, subject, snippet, from_name, from_email, \
     participants, recipients, last_date, message_count, read, star, mailboxes, labels, \
     attachments, snooze, pin, mute, follow_up, flag";

/// [`SUMMARY_COLUMNS`], each qualified with `ts.`, for a query that names `thread_summary ts`
/// beside another table.
///
/// Column by column, not by text replacement: a later column whose name ends in `thread` must
/// not be rewritten along with `thread`.
pub(super) fn qualified_summary_columns() -> String {
    SUMMARY_COLUMNS
        .split(',')
        .map(|column| format!("ts.{}", column.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl SqliteStore {
    /// `db` is the connection the row came from, so the labels are read from the same world.
    pub(super) fn read_message(
        &self,
        db: &Connection,
        row: &Row<'_>,
    ) -> Result<Message, StoreError> {
        let id = MessageId::from_uuid(uuid("MessageId", &row.get::<_, String>(0)?)?);
        let labels = self.labels_of(db, id)?;
        message_from(id, row, labels)
    }

    pub(super) fn read_summary(&self, row: &Row<'_>) -> Result<ThreadSummary, StoreError> {
        Ok(ThreadSummary {
            id: ThreadId::from_uuid(uuid("ThreadId", &row.get::<_, String>(0)?)?),
            account: mail_domain::id::account_id_from_uuid(uuid(
                "AccountId",
                &row.get::<_, String>(1)?,
            )?),
            subject: row.get::<_, String>(2)?,
            snippet: row.get::<_, String>(3)?,
            from: Address {
                name: row.get::<_, Option<String>>(4)?,
                email: email("ThreadSummary.from", &row.get::<_, String>(5)?)?,
            },
            participants: json("participants", &row.get::<_, String>(6)?)?,
            recipients: json("recipients", &row.get::<_, String>(7)?)?,
            last_date: time("last_date", &row.get::<_, String>(8)?)?,
            message_count: row.get::<_, i64>(9)? as u32,
            read: json::<ReadState>("ReadState", &row.get::<_, String>(10)?)?,
            star: json::<Star>("Star", &row.get::<_, String>(11)?)?,
            flag: json::<Hue>("Hue", &row.get::<_, String>(19)?)?,
            mailboxes: json::<MailboxSet>("MailboxSet", &row.get::<_, String>(12)?)?,
            labels: json::<Vec<LabelId>>("labels", &row.get::<_, String>(13)?)?,
            attachments: json::<Attachments>("Attachments", &row.get::<_, String>(14)?)?,
            snooze: json::<Snooze>("Snooze", &row.get::<_, String>(15)?)?,
            pin: json::<Pin>("Pin", &row.get::<_, String>(16)?)?,
            mute: json::<Mute>("Mute", &row.get::<_, String>(17)?)?,
            follow_up: json::<FollowUp>("FollowUp", &row.get::<_, String>(18)?)?,
        })
    }

    /// Every label on this account, by name.
    ///
    /// For the search box, which needs a name to become a [`LabelId`], and for anything that
    /// wants to show the user what there is. Ordered by name so two calls agree.
    pub fn labels(
        &self,
        account: mail_domain::AccountId,
    ) -> Result<Vec<mail_domain::Label>, StoreError> {
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT id, name, color, origin FROM labels WHERE account = ?1 ORDER BY name",
        )?;
        let rows = stmt.query_map(params![account.to_string()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, color, origin) = row?;
            out.push(mail_domain::Label {
                id: uuid("LabelId", &id).map(LabelId::from_uuid)?,
                account: account.clone(),
                name,
                color: color
                    .as_deref()
                    .map(|text| json::<Hue>("Hue", text))
                    .transpose()?,
                origin: json("LabelOrigin", &origin)?,
            });
        }
        Ok(out)
    }

    /// `db` rather than reaching for one: this is called both from a read and from inside
    /// `write_patch`'s transaction, and those are two different worlds. See `SqliteStore::reader`.
    pub(super) fn labels_of(
        &self,
        db: &Connection,
        message: MessageId,
    ) -> Result<Vec<LabelId>, StoreError> {
        let mut stmt = db
            .prepare_cached("SELECT label FROM message_labels WHERE message = ?1 ORDER BY label")?;
        let rows = stmt.query_map(params![message.to_string()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for text in rows {
            out.push(LabelId::from_uuid(uuid("LabelId", &text?)?));
        }
        Ok(out)
    }

    /// Every message of a thread, oldest first.
    pub(super) fn messages_of(
        &self,
        db: &Connection,
        thread: ThreadId,
    ) -> Result<Vec<Message>, StoreError> {
        let sql =
            format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE thread = ?1 ORDER BY date, id");
        let mut labels = self.labels_in(db, thread)?;
        let mut stmt = db.prepare_cached(&sql)?;
        let mut rows = stmt.query(params![thread.to_string()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let id = MessageId::from_uuid(uuid("MessageId", &row.get::<_, String>(0)?)?);
            // A message with no labels has no rows, and so no entry.
            let held = labels.remove(&id).unwrap_or_default();
            out.push(message_from(id, row, held)?);
        }
        Ok(out)
    }

    /// The labels of every message in a thread, in one query rather than one per message.
    ///
    /// Each message's in the order `labels_of` gives, so a message reads the same either way.
    fn labels_in(
        &self,
        db: &Connection,
        thread: ThreadId,
    ) -> Result<HashMap<MessageId, Vec<LabelId>>, StoreError> {
        let mut stmt = db.prepare_cached(
            "SELECT ml.message, ml.label FROM message_labels ml
             JOIN messages m ON m.id = ml.message
             WHERE m.thread = ?1 ORDER BY ml.label",
        )?;
        let rows = stmt.query_map(params![thread.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out: HashMap<MessageId, Vec<LabelId>> = HashMap::new();
        for row in rows {
            let (message, label) = row?;
            out.entry(MessageId::from_uuid(uuid("MessageId", &message)?))
                .or_default()
                .push(LabelId::from_uuid(uuid("LabelId", &label)?));
        }
        Ok(out)
    }

    /// The ids of a thread's messages, oldest first: the order `messages_of` reads them in.
    fn message_ids_of(
        &self,
        db: &Connection,
        thread: ThreadId,
    ) -> Result<Vec<MessageId>, StoreError> {
        let mut stmt =
            db.prepare_cached("SELECT id FROM messages WHERE thread = ?1 ORDER BY date, id")?;
        let rows = stmt.query_map(params![thread.to_string()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for text in rows {
            out.push(MessageId::from_uuid(uuid("MessageId", &text?)?));
        }
        Ok(out)
    }

    pub(super) fn summary_of(
        &self,
        db: &Connection,
        thread: ThreadId,
    ) -> Result<ThreadSummary, StoreError> {
        let sql = format!("SELECT {SUMMARY_COLUMNS} FROM thread_summary WHERE thread = ?1");
        let mut stmt = db.prepare_cached(&sql)?;
        let mut rows = stmt.query(params![thread.to_string()])?;
        match rows.next()? {
            Some(row) => self.read_summary(row),
            None => Err(StoreError::NoThread(thread)),
        }
    }

    /// Every summary with a reminder. The `WHERE` is the partial index's own (migration 0027),
    /// so the waiting list is read from the index rather than from every conversation.
    pub(super) fn load_follow_ups(&self) -> Result<Vec<ThreadSummary>, StoreError> {
        let db = self.reader();
        let sql = format!(
            "SELECT {SUMMARY_COLUMNS} FROM thread_summary \
             WHERE json_extract(follow_up, '$.kind') <> 'inactive'"
        );
        let mut stmt = db.prepare_cached(&sql)?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(self.read_summary(row)?);
        }
        Ok(crate::follow_up::in_due_order(out))
    }

    pub(super) fn load_thread(&self, id: ThreadId) -> Result<Thread, StoreError> {
        let db = self.reader();
        let summary = self.summary_of(&db, id)?;
        let messages = self.message_ids_of(&db, id)?;
        Ok(Thread { summary, messages })
    }
}

/// A stored `Message-ID` column, which was written from an [`RfcMessageId`] and so parses back; one
/// that does not is a corrupt row.
fn rfc_id(what: &str, stored: Option<String>) -> Result<Option<RfcMessageId>, StoreError> {
    stored
        .map(|text| {
            RfcMessageId::parse(&text).ok_or_else(|| StoreError::Decode {
                what: what.to_owned(),
                why: format!("not a usable Message-ID: {text:?}"),
            })
        })
        .transpose()
}

/// A message from a `MESSAGE_COLUMNS` row whose id is already decoded, with its labels.
fn message_from(id: MessageId, row: &Row<'_>, labels: Vec<LabelId>) -> Result<Message, StoreError> {
    let recipients: Recipients = json("Message.recipients", &row.get::<_, String>(7)?)?;
    Ok(Message {
        id,
        thread: ThreadId::from_uuid(uuid("ThreadId", &row.get::<_, String>(1)?)?),
        account: mail_domain::id::account_id_from_uuid(uuid(
            "AccountId",
            &row.get::<_, String>(2)?,
        )?),
        key: json::<MessageKey>("MessageKey", &row.get::<_, String>(3)?)?,
        date: time("Message.date", &row.get::<_, String>(4)?)?,
        from: Address {
            name: row.get::<_, Option<String>>(5)?,
            email: email("Message.from", &row.get::<_, String>(6)?)?,
        },
        reply_to: recipients.reply_to,
        to: recipients.to,
        cc: recipients.cc,
        bcc: recipients.bcc,
        subject: row.get::<_, String>(8)?,
        in_reply_to: rfc_id("Message.in_reply_to", row.get::<_, Option<String>>(9)?)?,
        references: json("Message.references", &row.get::<_, String>(10)?)?,
        rfc_message_id: rfc_id("Message.rfc_message_id", row.get::<_, Option<String>>(11)?)?,
        read: json("ReadState", &row.get::<_, String>(12)?)?,
        star: json("Star", &row.get::<_, String>(13)?)?,
        flag: json("Hue", &row.get::<_, String>(18)?)?,
        mailbox: json::<MailboxRole>("MailboxRole", &row.get::<_, String>(14)?)?,
        labels,
        // A NULL body_raw is headers-only, which is a normal state after a POP3 TOP
        // pass or an IMAP envelope fetch — not a corrupt row.
        body: match row.get::<_, Option<String>>(16)? {
            Some(raw) => Body::Present {
                text: row.get::<_, Option<String>>(15)?,
                raw: BlobId::from_uuid(uuid("BlobId", &raw)?),
            },
            None => Body::Absent,
        },
        attachments: json::<Vec<Attachment>>("attachments", &row.get::<_, String>(17)?)?,
    })
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::db(e)
    }
}
