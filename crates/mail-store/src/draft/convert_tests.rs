use mail_domain::{
    ContentId, Draft, Mode, PendingAttachment, Priority, ReceiptRequest, SendState, Template,
};

use super::*;
use crate::fixture::{at, draft, hash, id, person, template};

fn attachments() -> Vec<Attachment> {
    vec![
        Attachment {
            name: "notes.txt".to_owned(),
            mime: "text/plain".to_owned(),
            blob: hash(1),
            content_id: None,
        },
        Attachment {
            name: "logo.png".to_owned(),
            mime: "image/png".to_owned(),
            blob: hash(2),
            content_id: ContentId::parse("<logo@example.test>"),
        },
    ]
}

/// A draft with every field that is not a default set, and no `reply_to`, which the domain's
/// draft has no place for.
fn full_draft() -> Record {
    let ada = id("ada");
    Record {
        cc: vec![person("carbon@example.test")],
        bcc: vec![person("blind@example.test")],
        in_reply_to: Some(mail_domain::MessageId::generate()),
        forward_of: Some(mail_domain::MessageId::generate()),
        html: Some("<p>hello</p>".to_owned()),
        attachments: attachments(),
        receipt: ReceiptRequest::Requested,
        openpgp: Some(Mode::Sign),
        smime: None,
        priority: Priority::High,
        delivery: mail_domain::DeliveryReport::Requested,
        automatic: true,
        state: SendState::Sent {
            at: at(5),
            message: Some(mail_domain::MessageId::generate()),
        },
        ..draft(
            &ada,
            mail_domain::IdentityId::generate(),
            "Re: the thing",
            10,
        )
    }
}

#[test]
fn a_draft_record_reads_as_a_draft_and_writes_back_equal() {
    let record = full_draft();
    assert_eq!(Record::from(&Draft::from(record.clone())), record);
}

#[test]
fn a_draft_writes_as_a_record_and_reads_back_equal() {
    let draft = Draft::from(full_draft());
    assert_eq!(Draft::from(Record::from(&draft)), draft);
}

#[test]
fn a_draft_reply_to_is_left_out_going_up_and_empty_going_down() {
    let record = Record {
        reply_to: vec![person("list@example.test")],
        ..full_draft()
    };
    let draft = Draft::from(record.clone());
    assert_eq!(Record::from(&draft).reply_to, Vec::new());
    assert_eq!(
        Record::from(&draft),
        Record {
            reply_to: Vec::new(),
            ..record
        }
    );
}

#[test]
fn an_attachment_round_trips_with_its_content_id() {
    let kept = attachments();
    let pending: Vec<_> = kept.iter().cloned().map(PendingAttachment::from).collect();
    assert_eq!(pending[1].cid, ContentId::parse("<logo@example.test>"));
    assert_eq!(
        pending[0].mime,
        mail_domain::media_type::parse("text/plain")
    );
    assert_eq!(
        pending.iter().map(Attachment::from).collect::<Vec<_>>(),
        kept
    );
}

#[test]
fn a_template_record_reads_as_a_template_and_writes_back_equal() {
    let record = TemplateRecord {
        to: vec![person("one@example.test")],
        cc: vec![person("carbon@example.test")],
        bcc: vec![person("blind@example.test")],
        html: Some("<p>body</p>".to_owned()),
        attachments: attachments(),
        receipt: ReceiptRequest::Requested,
        openpgp: Some(Mode::Encrypt),
        smime: None,
        ..template(&id("ada"), mail_domain::IdentityId::generate(), "Weekly")
    };
    assert_eq!(
        TemplateRecord::from(&Template::from(record.clone())),
        record
    );
}

#[test]
fn a_template_writes_as_a_record_and_reads_back_equal() {
    let record = TemplateRecord {
        attachments: attachments(),
        smime: Some(Mode::Sign),
        ..template(&id("ada"), mail_domain::IdentityId::generate(), "Weekly")
    };
    let template = Template::from(record);
    assert_eq!(Template::from(TemplateRecord::from(&template)), template);
}
