//! Templates from the command line: keep a draft as one, start a draft from one, and tidy up.
//!
//! Local only, and deliberately so: a template never goes to the server's Drafts folder, where
//! another client would list it as a message waiting to be sent. See `mail_domain::template`.
//!
//! The store keeps a Reply-To on a draft and on a template that [`Draft`] and [`Template`] have no
//! place for: it goes from a draft to the template made of it, and from a template to the draft
//! started from it, by the records.

use crate::compose::{draft_of, save as save_draft};
use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::*;
use mail_store::draft::{self, TemplateRecord};
use mail_store::{Reads, StoreError, Write};

/// The template `id` as it is stored, or the [`StoreError::NotFound`] that says there is none.
async fn kept(reads: &mut impl Reads, id: TemplateId) -> Result<TemplateRecord, StoreError> {
    draft::template(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "template" })
}

/// Keep `draft` as a template called `name`, returning it. The draft is left where it was.
pub async fn save(
    write: &mut Write,
    draft: DraftId,
    name: &str,
    now: Timestamp,
) -> Result<Template, CoreError> {
    let stored = draft_of(write, draft).await?;
    let template = Template::from_draft(&stored, name, now);
    let reply_to = draft::get(write, draft)
        .await?
        .map(|record| record.reply_to)
        // A draft that is not stored has none, and `draft_of` found it.
        .unwrap_or_default();
    let record = TemplateRecord {
        reply_to,
        ..TemplateRecord::from(&template)
    };
    draft::put_template(write, &record).await?;
    Ok(template)
}

/// Start a new draft from a template, returning it. The template is left as it was.
///
/// `to`, when not empty, replaces the template's `To`: the usual reason to start from a
/// template is the same words to someone else. `Cc` and `Bcc` come from the template as kept.
pub async fn start(
    write: &mut Write,
    template: TemplateId,
    to: &[Address],
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let record = kept(write, template).await?;
    let reply_to = record.reply_to.clone();
    let mut draft = Template::from(record).draft(now);
    if !to.is_empty() {
        draft.to = to.to_vec();
    }
    save_draft(write, &draft).await?;
    if !reply_to.is_empty() {
        let started = draft::get(write, draft.id)
            .await?
            .ok_or(StoreError::NotFound { what: "draft" })?;
        draft::put(
            write,
            &draft::Record {
                reply_to,
                ..started
            },
        )
        .await?;
    }
    Ok(draft)
}

/// A template [`delete`] took, with all that was stored of it, for [`restore`] to put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deleted {
    pub template: Template,
    pub reply_to: Vec<Address>,
}

/// Delete a template, returning it as it was.
pub async fn delete(write: &mut Write, template: TemplateId) -> Result<Deleted, CoreError> {
    let record = kept(write, template).await?;
    draft::remove_template(write, template).await?;
    Ok(Deleted {
        reply_to: record.reply_to.clone(),
        template: Template::from(record),
    })
}

/// Put back a template [`delete`] took, under its own id.
pub async fn restore(write: &mut Write, had: &Deleted) -> Result<(), CoreError> {
    let record = TemplateRecord {
        reply_to: had.reply_to.clone(),
        ..TemplateRecord::from(&had.template)
    };
    draft::put_template(write, &record).await?;
    Ok(())
}

/// Every template on every account, as `(account address, template)`, accounts oldest first.
pub async fn all(reads: &mut impl Reads) -> Result<Vec<(String, Template)>, CoreError> {
    let accounts = crate::compose::sending_accounts(reads).await;
    let mut all = Vec::new();
    for (address, account) in accounts {
        let records = draft::templates(reads, &account).await?;
        all.extend(
            records
                .into_iter()
                .map(|record| (address.clone(), Template::from(record))),
        );
    }
    Ok(all)
}
