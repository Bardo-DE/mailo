//! Drafts and templates: the tables `draft`, `draft_address`, `draft_attachment`,
//! `draft_original`, `draft_original_picture`, `template`, `template_address` and
//! `template_attachment`, and the reminders `follow_up_held` keeps for a
//! message that has not left, and the links `draft_copy` keeps to the copies on a server, with what a fetch of
//! them leaves behind: `draft_successor` and `draft_refused`.
//!
//! A draft or a template is one row and the rows of its addresses and its attachments, written
//! together. An attachment's bytes are a blob, stored by [`attach`], and its row names the hash.
//! A draft's queued submission and upload go with it when it is removed; the reminder held for it
//! does not, since it is for the message after the draft is gone.

use jiff::Timestamp;
use mail_domain::BlobHash;
use mail_domain::{
    AccountId, Address, ContentId, DeliveryReport, DraftId, IdentityId, MessageId, Mode, Priority,
    ReceiptRequest, ReplyStands, SendState, ThreadId,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use std::collections::BTreeMap;

use crate::codec::{self, AddressKind, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, blob};

mod convert;
#[cfg(test)]
mod convert_tests;
mod copy;
mod follow;
mod held;
mod template;
#[cfg(test)]
mod tests;

pub use copy::{
    DraftCopy, Place, doubt, doubted, link, links, links_of, place, relink, unlink, unwant,
    unwant_one,
};
pub use follow::{
    Refused, Waits, forget_refused, refuse, refused, refused_count, replaced, successor,
};
pub use held::{Held, held, held_for, hold, release};
pub use template::{TemplateRecord, put_template, remove_template, template, templates};

const GET: &str = include_str!("../sql/draft/get.sql");
const LIST: &str = include_str!("../sql/draft/list.sql");
const UPSERT: &str = include_str!("../sql/draft/upsert.sql");
const ADDRESSES: &str = include_str!("../sql/draft/addresses.sql");
const ADDRESS_CLEAR: &str = include_str!("../sql/draft/address_clear.sql");
const ADDRESS_INSERT: &str = include_str!("../sql/draft/address_insert.sql");
const ATTACHMENTS: &str = include_str!("../sql/draft/attachments.sql");
const ATTACHMENT_CLEAR: &str = include_str!("../sql/draft/attachment_clear.sql");
const ATTACHMENT_INSERT: &str = include_str!("../sql/draft/attachment_insert.sql");
const ORIGINAL: &str = include_str!("../sql/draft/original.sql");
const ORIGINAL_CLEAR: &str = include_str!("../sql/draft/original_clear.sql");
const ORIGINAL_INSERT: &str = include_str!("../sql/draft/original_insert.sql");
const ORIGINAL_PICTURES: &str = include_str!("../sql/draft/original_pictures.sql");
const ORIGINAL_PICTURE_INSERT: &str = include_str!("../sql/draft/original_picture_insert.sql");
const REMOVE: &str = include_str!("../sql/draft/remove.sql");
const WITHDRAW: &str = include_str!("../sql/draft/withdraw.sql");
const SET_STATE: &str = include_str!("../sql/draft/set_state.sql");
const UNSENT_REPLIES: &str = include_str!("../sql/draft/unsent_replies.sql");
const STRANDED: &str = include_str!("../sql/draft/stranded.sql");
const UNSAID_FAILURES: &str = include_str!("../sql/draft/unsaid_failures.sql");
const SET_FAILURE_SAID: &str = include_str!("../sql/draft/set_failure_said.sql");

/// A file attached to a draft or a template: bytes in the blob store, named by their hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    /// The declared media type, as written.
    pub mime: String,
    pub blob: BlobHash,
    /// The `Content-ID` of an image the HTML body shows by `cid:`, for a part that goes out
    /// inline.
    pub content_id: Option<ContentId>,
}

/// The message a forward passes on as it was written, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Original {
    pub text: String,
    pub html: BlobHash,
    pub pictures: Vec<Attachment>,
}

/// A draft as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: DraftId,
    pub account: AccountId,
    pub identity: IdentityId,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub subject: String,
    /// The message this answers.
    pub in_reply_to: Option<MessageId>,
    /// The message this forwards.
    pub forward_of: Option<MessageId>,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    pub original: Option<Original>,
    pub receipt: ReceiptRequest,
    pub openpgp: Option<Mode>,
    pub smime: Option<Mode>,
    pub priority: Priority,
    pub delivery: DeliveryReport,
    /// Whether a rule made it, not a person.
    pub automatic: bool,
    pub state: SendState,
    pub updated: Timestamp,
}

/// The recipients of a draft or a template, a header at a time.
pub(crate) struct Recipients<'a> {
    pub to: &'a [Address],
    pub cc: &'a [Address],
    pub bcc: &'a [Address],
    pub reply_to: &'a [Address],
}

/// A draft, if there is one by this id.
pub async fn get(reads: &mut impl Reads, id: DraftId) -> Result<Option<Record>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    match row {
        Some(row) => Ok(Some(record_of(reads, &row).await?)),
        None => Ok(None),
    }
}

/// The drafts of an account, the most recently touched first.
pub async fn list(reads: &mut impl Reads, account: &AccountId) -> Result<Vec<Record>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    let mut drafts = Vec::with_capacity(rows.len());
    for row in &rows {
        drafts.push(record_of(reads, row).await?);
    }
    Ok(drafts)
}

/// The drafts of `account` that say they are on their way and have nothing queued to send them.
pub async fn stranded(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<DraftId>, StoreError> {
    let rows = sqlx::query(STRANDED)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| id_of(row, "id", DraftId::from_uuid, "draft"))
        .collect()
}

/// The drafts the person wrote whose send failed and whose failure nobody has claimed to say
/// ([`set_failure_said`]), the longest ago first.
pub async fn unsaid_failures(reads: &mut impl Reads) -> Result<Vec<DraftId>, StoreError> {
    let rows = sqlx::query(UNSAID_FAILURES)
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| id_of(row, "id", DraftId::from_uuid, "draft"))
        .collect()
}

/// Claims a draft's failure as said. Failing again the same way stays claimed until the draft is
/// taken up again or sent; failing another way does not. Nothing a person is shown changes.
pub async fn set_failure_said(write: &mut Write, draft: DraftId) -> Result<(), StoreError> {
    sqlx::query(SET_FAILURE_SAID)
        .bind(codec::id_blob(draft.as_uuid()))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The conversations of `account` with a reply that has not left, from whichever account, and how
/// it stands: a person's draft, not yet sent, that answers a message of theirs. A forward answers
/// none. Of several on one conversation, the foremost ([`ReplyStands::foremost`]).
pub async fn unsent_replies(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<BTreeMap<ThreadId, ReplyStands>, StoreError> {
    let rows = sqlx::query(UNSENT_REPLIES)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    let mut replies = BTreeMap::new();
    for row in &rows {
        let thread = id_of(row, "thread", ThreadId::from_uuid, "draft")?;
        let state = codec::state_from(
            &row.try_get::<String, _>("state")?,
            row.try_get("state_at")?,
            row.try_get("failed_reason")?,
            row.try_get::<Option<String>, _>("failed_retry")?.as_deref(),
            row.try_get::<Option<Vec<u8>>, _>("sent_message")?
                .as_deref(),
        )?;
        let Some(stands) = ReplyStands::of(&state) else {
            continue;
        };
        replies
            .entry(thread)
            .and_modify(|held: &mut ReplyStands| *held = held.foremost(stands))
            .or_insert(stands);
    }
    Ok(replies)
}

/// Stores the bytes of a file and says how a draft or a template attaches it.
pub async fn attach(
    write: &mut Write,
    name: &str,
    mime: &str,
    bytes: &[u8],
    content_id: Option<ContentId>,
) -> Result<Attachment, StoreError> {
    Ok(Attachment {
        name: name.to_owned(),
        mime: mime.to_owned(),
        blob: blob::put(write, bytes).await?,
        content_id,
    })
}

/// Keeps a draft, replacing the one with its id: its row, its addresses, its attachments and the
/// message it passes on together. What is queued for it stays. [`StoreError::Conflict`] when its account, identity,
/// message or a blob it names is not stored.
pub async fn put(write: &mut Write, draft: &Record) -> Result<(), StoreError> {
    let state = codec::state_columns(&draft.state)?;
    let id = codec::id_blob(draft.id.as_uuid());
    sqlx::query(UPSERT)
        .bind(&id)
        .bind(draft.account.as_str())
        .bind(codec::id_blob(draft.identity.as_uuid()))
        .bind(&draft.subject)
        .bind(draft.in_reply_to.map(|id| codec::id_blob(id.as_uuid())))
        .bind(draft.forward_of.map(|id| codec::id_blob(id.as_uuid())))
        .bind(&draft.text)
        .bind(&draft.html)
        .bind(state.word)
        .bind(state.at)
        .bind(state.reason)
        .bind(state.retry)
        .bind(state.message)
        .bind(codec::millis(draft.updated))
        .bind(draft.receipt.word())
        .bind(draft.openpgp.map(Word::word))
        .bind(draft.smime.map(Word::word))
        .bind(draft.priority.word())
        .bind(draft.delivery.word())
        .bind(draft.automatic)
        .execute(write.connection())
        .await?;
    let recipients = Recipients {
        to: &draft.to,
        cc: &draft.cc,
        bcc: &draft.bcc,
        reply_to: &draft.reply_to,
    };
    write_rows(
        write,
        &id,
        &recipients,
        &draft.attachments,
        [
            ADDRESS_CLEAR,
            ADDRESS_INSERT,
            ATTACHMENT_CLEAR,
            ATTACHMENT_INSERT,
        ],
    )
    .await?;
    write_original(write, &id, draft.original.as_ref()).await?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// Writes the message a draft passes on over the one it had.
async fn write_original(
    write: &mut Write,
    draft: &[u8],
    original: Option<&Original>,
) -> Result<(), StoreError> {
    // Its pictures go with it.
    sqlx::query(ORIGINAL_CLEAR)
        .bind(draft)
        .execute(write.connection())
        .await?;
    let Some(original) = original else {
        return Ok(());
    };
    sqlx::query(ORIGINAL_INSERT)
        .bind(draft)
        .bind(&original.text)
        .bind(codec::hash_blob(&original.html))
        .execute(write.connection())
        .await?;
    for (position, picture) in original.pictures.iter().enumerate() {
        sqlx::query(ORIGINAL_PICTURE_INSERT)
            .bind(draft)
            .bind(codec::int_of(position as u64))
            .bind(&picture.name)
            .bind(&picture.mime)
            .bind(codec::hash_blob(&picture.blob))
            .bind(picture.content_id.as_ref().map(ContentId::as_str))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

async fn original_of(reads: &mut impl Reads, draft: &[u8]) -> Result<Option<Original>, StoreError> {
    let Some(row) = sqlx::query(ORIGINAL)
        .bind(draft)
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(Original {
        text: row.try_get("body_text")?,
        html: codec::hash_from(&row.try_get::<Vec<u8>, _>("html")?)
            .map_err(unreadable("forwarded message blob"))?,
        pictures: files_of(reads, draft, ORIGINAL_PICTURES).await?,
    }))
}

/// Moves a draft to a send state without touching the rest of it, and says it was touched at
/// `now`. [`StoreError::NotFound`] when there is no such draft.
pub async fn set_state(
    write: &mut Write,
    id: DraftId,
    state: &SendState,
    now: Timestamp,
) -> Result<(), StoreError> {
    let state = codec::state_columns(state)?;
    let done = sqlx::query(SET_STATE)
        .bind(state.word)
        .bind(state.at)
        .bind(state.reason)
        .bind(state.retry)
        .bind(state.message)
        .bind(codec::millis(now))
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    crate::account::changed(done, "draft")?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// Removes a draft, with its addresses and attachments and the submission and upload queued for
/// it, which would otherwise send or keep a message nobody can see. A reminder held for it stays.
/// A submission queued under a draft id with no draft row (a redirect) is withdrawn the same way.
/// Whether there was either.
pub async fn remove(write: &mut Write, id: DraftId) -> Result<bool, StoreError> {
    let blob = codec::id_blob(id.as_uuid());
    let withdrawn = sqlx::query(WITHDRAW)
        .bind(&blob)
        .execute(write.connection())
        .await?
        .rows_affected();
    let removed = sqlx::query(REMOVE)
        .bind(&blob)
        .execute(write.connection())
        .await?
        .rows_affected();
    if removed > 0 {
        write.touch(Areas::DRAFTS);
    }
    if withdrawn > 0 {
        write.touch(Areas::OUTBOX);
    }
    Ok(removed + withdrawn > 0)
}

/// Writes a draft's or a template's addresses and attachments over those it had, with the four
/// statements that clear and insert each.
pub(crate) async fn write_rows(
    write: &mut Write,
    owner: &[u8],
    recipients: &Recipients<'_>,
    attachments: &[Attachment],
    [
        address_clear,
        address_insert,
        attachment_clear,
        attachment_insert,
    ]: [&'static str; 4],
) -> Result<(), StoreError> {
    sqlx::query(address_clear)
        .bind(owner)
        .execute(write.connection())
        .await?;
    let kinds = [
        (AddressKind::To, recipients.to),
        (AddressKind::Cc, recipients.cc),
        (AddressKind::Bcc, recipients.bcc),
        (AddressKind::ReplyTo, recipients.reply_to),
    ];
    for (kind, addresses) in kinds {
        for (position, address) in addresses.iter().enumerate() {
            sqlx::query(address_insert)
                .bind(owner)
                .bind(kind.word())
                .bind(codec::int_of(position as u64))
                .bind(&address.name)
                .bind(address.email.as_str())
                .execute(write.connection())
                .await?;
        }
    }
    sqlx::query(attachment_clear)
        .bind(owner)
        .execute(write.connection())
        .await?;
    for (position, attachment) in attachments.iter().enumerate() {
        sqlx::query(attachment_insert)
            .bind(owner)
            .bind(codec::int_of(position as u64))
            .bind(&attachment.name)
            .bind(&attachment.mime)
            .bind(codec::hash_blob(&attachment.blob))
            .bind(attachment.content_id.as_ref().map(ContentId::as_str))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// The addresses of a draft or a template by header, and its attachments in order, read with the
/// statements that list each.
pub(crate) async fn read_rows(
    reads: &mut impl Reads,
    owner: &[u8],
    addresses: &'static str,
    attachments: &'static str,
) -> Result<(OwnedRecipients, Vec<Attachment>), StoreError> {
    let mut recipients = OwnedRecipients::default();
    let rows = sqlx::query(addresses)
        .bind(owner)
        .fetch_all(reads.connection())
        .await?;
    for row in &rows {
        let kind = AddressKind::from_word(&row.try_get::<String, _>("kind")?)
            .map_err(unreadable("address kind"))?;
        let address =
            codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
                .map_err(unreadable("address"))?;
        match kind {
            AddressKind::To => recipients.to.push(address),
            AddressKind::Cc => recipients.cc.push(address),
            AddressKind::Bcc => recipients.bcc.push(address),
            AddressKind::ReplyTo => recipients.reply_to.push(address),
        }
    }
    let files = files_of(reads, owner, attachments).await?;
    Ok((recipients, files))
}

/// The files `statement` lists for `owner`, in order.
async fn files_of(
    reads: &mut impl Reads,
    owner: &[u8],
    statement: &'static str,
) -> Result<Vec<Attachment>, StoreError> {
    let rows = sqlx::query(statement)
        .bind(owner)
        .fetch_all(reads.connection())
        .await?;
    let mut files = Vec::with_capacity(rows.len());
    for row in &rows {
        files.push(Attachment {
            name: row.try_get("name")?,
            mime: row.try_get("mime")?,
            blob: codec::hash_from(&row.try_get::<Vec<u8>, _>("blob")?)
                .map_err(unreadable("attachment blob"))?,
            content_id: row
                .try_get::<Option<String>, _>("content_id")?
                .map(|text| {
                    ContentId::parse(&text).ok_or(StoreError::Unreadable {
                        what: "attachment content id",
                        why: codec::DecodeError::Word {
                            kind: "content id",
                            word: text,
                        },
                    })
                })
                .transpose()?,
        });
    }
    Ok(files)
}

/// The recipients of a stored draft or template, by header.
#[derive(Debug, Default)]
pub(crate) struct OwnedRecipients {
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
}

pub(crate) fn id_of<T>(
    row: &SqliteRow,
    column: &str,
    make: impl Fn(uuid::Uuid) -> T,
    what: &'static str,
) -> Result<T, StoreError> {
    codec::id_from(&row.try_get::<Vec<u8>, _>(column)?)
        .map(make)
        .map_err(unreadable(what))
}

async fn record_of(reads: &mut impl Reads, row: &SqliteRow) -> Result<Record, StoreError> {
    let what = "draft";
    let id = codec::id_from(&row.try_get::<Vec<u8>, _>("id")?).map_err(unreadable(what))?;
    let (recipients, attachments) =
        read_rows(reads, &codec::id_blob(&id), ADDRESSES, ATTACHMENTS).await?;
    let original = original_of(reads, &codec::id_blob(&id)).await?;
    let message = |column| -> Result<Option<MessageId>, StoreError> {
        row.try_get::<Option<Vec<u8>>, _>(column)?
            .map(|bytes| {
                codec::id_from(&bytes)
                    .map(MessageId::from_uuid)
                    .map_err(unreadable(what))
            })
            .transpose()
    };
    let state = codec::state_from(
        &row.try_get::<String, _>("state")?,
        row.try_get("state_at")?,
        row.try_get("failed_reason")?,
        row.try_get::<Option<String>, _>("failed_retry")?.as_deref(),
        row.try_get::<Option<Vec<u8>>, _>("sent_message")?
            .as_deref(),
    )?;
    Ok(Record {
        id: DraftId::from_uuid(id),
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        identity: id_of(row, "identity", IdentityId::from_uuid, what)?,
        to: recipients.to,
        cc: recipients.cc,
        bcc: recipients.bcc,
        reply_to: recipients.reply_to,
        subject: row.try_get("subject")?,
        in_reply_to: message("in_reply_to")?,
        forward_of: message("forward_of")?,
        text: row.try_get("body_text")?,
        html: row.try_get("body_html")?,
        attachments,
        original,
        receipt: ReceiptRequest::from_word(&row.try_get::<String, _>("receipt")?)
            .map_err(unreadable(what))?,
        openpgp: codec::mode_from(row.try_get("openpgp")?).map_err(unreadable(what))?,
        smime: codec::mode_from(row.try_get("smime")?).map_err(unreadable(what))?,
        priority: Priority::from_word(&row.try_get::<String, _>("priority")?)
            .map_err(unreadable(what))?,
        delivery: DeliveryReport::from_word(&row.try_get::<String, _>("delivery")?)
            .map_err(unreadable(what))?,
        automatic: row.try_get("automatic")?,
        state,
        updated: codec::instant_from(row.try_get("updated_at")?).map_err(unreadable(what))?,
    })
}
