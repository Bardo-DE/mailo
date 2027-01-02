//! The draft, the template and the attachment as the domain has them and as the store keeps them.
//!
//! The store's records keep a `reply_to` that the domain's [`Draft`] and [`Template`] have no
//! place for: going up it is dropped, going down it is empty. A draft the core holds, written and
//! read back, is therefore equal to itself; a record with a `reply_to` read as a domain value and
//! written back loses it, so a caller that edits a stored draft through [`Draft`] keeps the
//! record's `reply_to` itself.
//!
//! An attachment's media type is the text the sender wrote in the record and a parsed one in the
//! domain; going up it is read by [`media_type::parse`], so one that names no type reads as
//! `application/octet-stream`.

use mail_domain::{Draft, Original, PendingAttachment, Template, media_type};

use super::{Attachment, Original as StoredOriginal, Record, TemplateRecord};

impl From<Attachment> for PendingAttachment {
    fn from(attachment: Attachment) -> Self {
        PendingAttachment {
            name: attachment.name,
            mime: media_type::parse(&attachment.mime),
            blob: attachment.blob,
            cid: attachment.content_id,
        }
    }
}

impl From<&PendingAttachment> for Attachment {
    fn from(attachment: &PendingAttachment) -> Self {
        Attachment {
            name: attachment.name.clone(),
            mime: attachment.mime.to_string(),
            blob: attachment.blob,
            content_id: attachment.cid.clone(),
        }
    }
}

impl From<StoredOriginal> for Original {
    fn from(original: StoredOriginal) -> Self {
        Original {
            text: original.text,
            html: original.html,
            pictures: original
                .pictures
                .into_iter()
                .map(PendingAttachment::from)
                .collect(),
        }
    }
}

impl From<&Original> for StoredOriginal {
    fn from(original: &Original) -> Self {
        StoredOriginal {
            text: original.text.clone(),
            html: original.html,
            pictures: original.pictures.iter().map(Attachment::from).collect(),
        }
    }
}

impl From<Record> for Draft {
    /// The draft a record is, without its `reply_to`.
    fn from(record: Record) -> Self {
        Draft {
            id: record.id,
            account: record.account,
            identity: record.identity,
            to: record.to,
            cc: record.cc,
            bcc: record.bcc,
            subject: record.subject,
            in_reply_to: record.in_reply_to,
            forward_of: record.forward_of,
            text: record.text,
            html: record.html,
            attachments: record
                .attachments
                .into_iter()
                .map(PendingAttachment::from)
                .collect(),
            original: record.original.map(Original::from),
            receipt: record.receipt,
            openpgp: record.openpgp,
            smime: record.smime,
            priority: record.priority,
            delivery: record.delivery,
            automatic: record.automatic,
            state: record.state,
            updated: record.updated,
        }
    }
}

impl From<&Draft> for Record {
    /// What is written for a draft, with an empty `reply_to`.
    fn from(draft: &Draft) -> Self {
        Record {
            id: draft.id,
            account: draft.account.clone(),
            identity: draft.identity,
            to: draft.to.clone(),
            cc: draft.cc.clone(),
            bcc: draft.bcc.clone(),
            reply_to: Vec::new(),
            subject: draft.subject.clone(),
            in_reply_to: draft.in_reply_to,
            forward_of: draft.forward_of,
            text: draft.text.clone(),
            html: draft.html.clone(),
            attachments: draft.attachments.iter().map(Attachment::from).collect(),
            original: draft.original.as_ref().map(StoredOriginal::from),
            receipt: draft.receipt,
            openpgp: draft.openpgp,
            smime: draft.smime,
            priority: draft.priority,
            delivery: draft.delivery,
            automatic: draft.automatic,
            state: draft.state.clone(),
            updated: draft.updated,
        }
    }
}

impl From<TemplateRecord> for Template {
    /// The template a record is, without its `reply_to`.
    fn from(record: TemplateRecord) -> Self {
        Template {
            id: record.id,
            account: record.account,
            identity: record.identity,
            name: record.name,
            to: record.to,
            cc: record.cc,
            bcc: record.bcc,
            subject: record.subject,
            text: record.text,
            html: record.html,
            attachments: record
                .attachments
                .into_iter()
                .map(PendingAttachment::from)
                .collect(),
            receipt: record.receipt,
            openpgp: record.openpgp,
            smime: record.smime,
            updated: record.updated,
        }
    }
}

impl From<&Template> for TemplateRecord {
    /// What is written for a template, with an empty `reply_to`.
    fn from(template: &Template) -> Self {
        TemplateRecord {
            id: template.id,
            account: template.account.clone(),
            identity: template.identity,
            name: template.name.clone(),
            to: template.to.clone(),
            cc: template.cc.clone(),
            bcc: template.bcc.clone(),
            reply_to: Vec::new(),
            subject: template.subject.clone(),
            text: template.text.clone(),
            html: template.html.clone(),
            attachments: template.attachments.iter().map(Attachment::from).collect(),
            receipt: template.receipt,
            openpgp: template.openpgp,
            smime: template.smime,
            updated: template.updated,
        }
    }
}
