use super::{expected, restored_blobs};
use jiff::Timestamp;
use mail_domain::testing::{at, message};
use mail_domain::{
    Attachment, BlobHash, Change, ChangeId, DraftId, Expect, Inline, MessageId, PartContent, Patch,
    SendState,
};

fn draft_expect(updated: Timestamp, state: SendState) -> Expect {
    Expect::Draft {
        draft: DraftId::generate(),
        updated,
        state,
    }
}

#[test]
fn a_draft_is_what_was_expected_only_as_it_was_read() {
    let expect = draft_expect(at(5), SendState::Editing);
    let cases = [
        ("as it was read", Some((at(5), &SendState::Editing)), true),
        ("saved since", Some((at(6), &SendState::Editing)), false),
        ("sent on", Some((at(5), &SendState::Queued)), false),
        ("gone", None, false),
    ];
    for (case, held, want) in cases {
        assert_eq!(expected(&expect, held), want, "{case}");
    }
}

fn part(content: PartContent) -> Attachment {
    Attachment {
        name: "a.txt".to_owned(),
        mime: "text/plain".parse().unwrap(),
        size: 1,
        content,
        inline: Inline::Attached,
    }
}

#[test]
fn an_undo_restores_the_blobs_of_a_message_it_puts_back_once_each() {
    let (raw, held) = (BlobHash::of(b"raw"), BlobHash::of(b"part"));
    let mut put_back = message(1, "ada@example.test", "s", "t");
    put_back.body = mail_domain::Body::Present { text: None, raw };
    put_back.attachments = vec![
        part(PartContent::Held(held)),
        part(PartContent::Held(raw)),
        part(PartContent::Inside { index: 0 }),
    ];
    let undo = Patch {
        id: ChangeId::generate(),
        changes: vec![
            Change::MessageUpsert(Box::new(put_back)),
            Change::MessageDelete(MessageId::generate()),
        ],
    };
    assert_eq!(restored_blobs(&undo), vec![raw, held]);
}
