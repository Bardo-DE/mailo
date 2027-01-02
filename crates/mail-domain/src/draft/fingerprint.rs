//! A draft's words as one hash, to tell whether they are the ones last agreed with a server.

use crate::blob_hash::BlobHash;
use crate::content::Address;
use crate::draft::{Draft, Original, PendingAttachment};
use crate::priority::Priority;
use crate::protect::Mode;
use crate::receipt::{DeliveryReport, ReceiptRequest};

impl Draft {
    /// The hash of everything a person can change in this draft. `id`, `account`, `state`,
    /// `updated` and `automatic` are no part of it.
    ///
    /// How a body's lines end, and the blank ones after the last, are no part of it either: a
    /// message on its way through a server has them written anew.
    ///
    /// The value is stored, so the encoding is fixed: the fields in the order below, each text
    /// behind its length, each list behind its count, each optional value behind a byte saying
    /// whether it is there.
    pub fn fingerprint(&self) -> BlobHash {
        // Every field is named: a new one does not compile until it is hashed or left out here.
        let Draft {
            id: _,
            account: _,
            identity,
            to,
            cc,
            bcc,
            subject,
            in_reply_to,
            forward_of,
            text,
            html,
            attachments,
            original,
            receipt,
            openpgp,
            smime,
            priority,
            delivery,
            automatic: _,
            state: _,
            updated: _,
        } = self;

        let mut out = Vec::new();
        put(&mut out, "mailo draft 1");
        put(&mut out, &identity.to_string());
        for list in [to, cc, bcc] {
            count(&mut out, list.len());
            for Address { name, email } in list {
                put_optional(&mut out, name.as_deref());
                put(&mut out, email.as_str());
            }
        }
        put(&mut out, subject);
        put_optional(&mut out, in_reply_to.map(|id| id.to_string()).as_deref());
        put_optional(&mut out, forward_of.map(|id| id.to_string()).as_deref());
        put(&mut out, &lines(text));
        put_optional(&mut out, html.as_deref().map(lines).as_deref());
        count(&mut out, attachments.len());
        for PendingAttachment {
            name,
            mime,
            blob,
            cid,
        } in attachments
        {
            put(&mut out, name);
            put(&mut out, mime.as_ref());
            out.extend_from_slice(blob.as_bytes());
            put_optional(&mut out, cid.as_ref().map(|cid| cid.as_str()));
        }
        out.push(match receipt {
            ReceiptRequest::Unrequested => 0,
            ReceiptRequest::Requested => 1,
        });
        for mode in [openpgp, smime] {
            out.push(match mode {
                None => 0,
                Some(Mode::Sign) => 1,
                Some(Mode::Encrypt) => 2,
                Some(Mode::SignAndEncrypt) => 3,
            });
        }
        out.push(match priority {
            Priority::Normal => 0,
            Priority::High => 1,
            Priority::Low => 2,
        });
        out.push(match delivery {
            DeliveryReport::Unrequested => 0,
            DeliveryReport::Requested => 1,
        });
        // Last, and nothing when there is none: a draft without one hashes as it always has.
        if let Some(Original {
            text,
            html,
            pictures,
        }) = original
        {
            put(&mut out, &lines(text));
            out.extend_from_slice(html.as_bytes());
            count(&mut out, pictures.len());
            for PendingAttachment {
                name,
                mime,
                blob,
                cid,
            } in pictures
            {
                put(&mut out, name);
                put(&mut out, mime.as_ref());
                out.extend_from_slice(blob.as_bytes());
                put_optional(&mut out, cid.as_ref().map(|cid| cid.as_str()));
            }
        }
        BlobHash::of(&out)
    }
}

/// `body` with every line ended by a line feed, and nothing after its last words.
fn lines(body: &str) -> String {
    body.replace("\r\n", "\n").trim_end_matches('\n').to_owned()
}

fn count(out: &mut Vec<u8>, count: usize) {
    // A `usize` is at most 64 bits on every target.
    out.extend_from_slice(&(count as u64).to_le_bytes());
}

fn put(out: &mut Vec<u8>, text: &str) {
    count(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

fn put_optional(out: &mut Vec<u8>, text: Option<&str>) {
    match text {
        None => out.push(0),
        Some(text) => {
            out.push(1);
            put(out, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::SendState;
    use crate::id::{DraftId, IdentityId, MessageId, new_account_id};
    use crate::testing::identity;
    use uuid::Uuid;

    fn draft() -> Draft {
        let mut identity = identity();
        identity.id = IdentityId::from_uuid(Uuid::from_u128(1));
        let mut draft = Draft::blank(&identity, crate::testing::now());
        draft.to = vec![Address::named(
            "Ada",
            "ada@example.test".parse().expect("an address"),
        )];
        draft.subject = "Lunch".to_owned();
        draft.text = "At noon?".to_owned();
        draft
    }

    #[test]
    fn a_stored_value_keeps_its_meaning() {
        assert_eq!(
            draft().fingerprint().to_string(),
            "7e05bb19d48a56dcb0de83bf4d0aab7695fa44af55471f05b6ccd380b176be0c"
        );
    }

    #[test]
    fn a_line_says_the_same_however_it_ends() {
        let two = |text: &str| Draft {
            text: text.to_owned(),
            html: Some(text.to_owned()),
            ..draft()
        };
        assert_eq!(
            two("At noon?\r\nOr one?\r\n").fingerprint(),
            two("At noon?\nOr one?").fingerprint()
        );
    }

    #[test]
    fn only_what_a_person_can_change_moves_it() {
        type Change = fn(&mut Draft);
        let cases: &[(&str, Change, bool)] = &[
            ("id", |d| d.id = DraftId::generate(), false),
            ("account", |d| d.account = new_account_id(), false),
            ("state", |d| d.state = SendState::Queued, false),
            ("updated", |d| d.updated = crate::testing::at(5), false),
            ("automatic", |d| d.automatic = true, false),
            ("identity", |d| d.identity = IdentityId::generate(), true),
            ("recipient list", |d| d.cc = std::mem::take(&mut d.to), true),
            ("name", |d| d.to[0].name = None, true),
            // The same letters, split elsewhere between two fields.
            (
                "boundary",
                |d| {
                    d.subject = "LunchAt".to_owned();
                    d.text = " noon?".to_owned();
                },
                true,
            ),
            ("a last line break", |d| d.text.push_str("\r\n"), false),
            ("another line", |d| d.text.push_str("\r\nOr one?"), true),
            ("html", |d| d.html = Some(String::new()), true),
            (
                "in reply to",
                |d| d.in_reply_to = Some(MessageId::generate()),
                true,
            ),
            (
                "forward of",
                |d| d.forward_of = Some(MessageId::generate()),
                true,
            ),
            (
                "attachment",
                |d| {
                    d.attachments.push(PendingAttachment {
                        name: "a".to_owned(),
                        mime: mime::TEXT_PLAIN,
                        blob: BlobHash::of(b"a"),
                        cid: None,
                    })
                },
                true,
            ),
            ("receipt", |d| d.receipt = ReceiptRequest::Requested, true),
            ("openpgp", |d| d.openpgp = Some(Mode::Sign), true),
            ("smime", |d| d.smime = Some(Mode::Sign), true),
            ("priority", |d| d.priority = Priority::High, true),
            ("delivery", |d| d.delivery = DeliveryReport::Requested, true),
        ];
        let base = draft();
        for (name, change, moves) in cases {
            let mut changed = base.clone();
            change(&mut changed);
            assert_eq!(
                changed.fingerprint() != base.fingerprint(),
                *moves,
                "{name}"
            );
        }
    }
}
