//! Templates: messages kept to start new ones from. Local rows, never sent, with no state.

use jiff::Timestamp;
use mail_domain::{AccountId, Address, IdentityId, Mode, ReceiptRequest, TemplateId};
use sqlx::Row;

use super::{Attachment, Recipients, id_of, read_rows, write_rows};
use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const GET: &str = include_str!("../../sql/draft/template_get.sql");
const LIST: &str = include_str!("../../sql/draft/template_list.sql");
const UPSERT: &str = include_str!("../../sql/draft/template_upsert.sql");
const ADDRESSES: &str = include_str!("../../sql/draft/template_addresses.sql");
const ADDRESS_CLEAR: &str = include_str!("../../sql/draft/template_address_clear.sql");
const ADDRESS_INSERT: &str = include_str!("../../sql/draft/template_address_insert.sql");
const ATTACHMENTS: &str = include_str!("../../sql/draft/template_attachments.sql");
const ATTACHMENT_CLEAR: &str = include_str!("../../sql/draft/template_attachment_clear.sql");
const ATTACHMENT_INSERT: &str = include_str!("../../sql/draft/template_attachment_insert.sql");
const REMOVE: &str = include_str!("../../sql/draft/template_remove.sql");

/// A template as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateRecord {
    pub id: TemplateId,
    pub account: AccountId,
    /// The address a message started from it leaves from.
    pub identity: IdentityId,
    pub name: String,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    pub receipt: ReceiptRequest,
    pub openpgp: Option<Mode>,
    pub smime: Option<Mode>,
    pub updated: Timestamp,
}

/// A template, if there is one by this id.
pub async fn template(
    reads: &mut impl Reads,
    id: TemplateId,
) -> Result<Option<TemplateRecord>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    match row {
        Some(row) => Ok(Some(record_of(reads, &row).await?)),
        None => Ok(None),
    }
}

/// The templates of an account, by name without regard to ASCII case, then by id.
pub async fn templates(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<TemplateRecord>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(record_of(reads, row).await?);
    }
    Ok(out)
}

/// Keeps a template, replacing the one with its id, with its addresses and attachments.
/// [`StoreError::Conflict`] when its account, identity or a blob it names is not stored.
pub async fn put_template(write: &mut Write, template: &TemplateRecord) -> Result<(), StoreError> {
    let id = codec::id_blob(template.id.as_uuid());
    sqlx::query(UPSERT)
        .bind(&id)
        .bind(template.account.as_str())
        .bind(codec::id_blob(template.identity.as_uuid()))
        .bind(&template.name)
        .bind(&template.subject)
        .bind(&template.text)
        .bind(&template.html)
        .bind(template.receipt.word())
        .bind(template.openpgp.map(Word::word))
        .bind(template.smime.map(Word::word))
        .bind(codec::millis(template.updated))
        .execute(write.connection())
        .await?;
    let recipients = Recipients {
        to: &template.to,
        cc: &template.cc,
        bcc: &template.bcc,
        reply_to: &template.reply_to,
    };
    write_rows(
        write,
        &id,
        &recipients,
        &template.attachments,
        [
            ADDRESS_CLEAR,
            ADDRESS_INSERT,
            ATTACHMENT_CLEAR,
            ATTACHMENT_INSERT,
        ],
    )
    .await?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// Removes a template. [`StoreError::NotFound`] when there is none by that id, so a mistyped id
/// is not taken for a removal.
pub async fn remove_template(write: &mut Write, id: TemplateId) -> Result<(), StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    crate::account::changed(done, "template")?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

async fn record_of(
    reads: &mut impl Reads,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<TemplateRecord, StoreError> {
    let what = "template";
    let id = id_of(row, "id", TemplateId::from_uuid, what)?;
    let (recipients, attachments) =
        read_rows(reads, &codec::id_blob(id.as_uuid()), ADDRESSES, ATTACHMENTS).await?;
    Ok(TemplateRecord {
        id,
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        identity: id_of(row, "identity", IdentityId::from_uuid, what)?,
        name: row.try_get("name")?,
        to: recipients.to,
        cc: recipients.cc,
        bcc: recipients.bcc,
        reply_to: recipients.reply_to,
        subject: row.try_get("subject")?,
        text: row.try_get("body_text")?,
        html: row.try_get("body_html")?,
        attachments,
        receipt: ReceiptRequest::from_word(&row.try_get::<String, _>("receipt")?)
            .map_err(unreadable(what))?,
        openpgp: codec::mode_from(row.try_get("openpgp")?).map_err(unreadable(what))?,
        smime: codec::mode_from(row.try_get("smime")?).map_err(unreadable(what))?,
        updated: codec::instant_from(row.try_get("updated_at")?).map_err(unreadable(what))?,
    })
}
