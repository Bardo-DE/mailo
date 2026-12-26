//! What assembling a batch makes of it, pinned through the public entry points alone, so the
//! split of assembly into parse, resolve and commit has something to be held to: threading
//! within a batch and onto what is stored, blobs written once, S/MIME signers learnt, and the
//! ids the messages come out with.

use crate::fixture::{acct_account, inbox, now, store};
use email_crypto::smime::{self, Options};
use email_crypto::testing::smime::{DATE, Person, identity, message, pki, rng};
use mail_core::Store;
use mail_core::fixtures::in_read;
use mail_core::runtime::{Arrival, Destination, absorb_counted, absorb_into};
use mail_domain::*;
use std::collections::BTreeSet;

fn pop(uidl: &str, raw: &str) -> Arrival {
    Arrival {
        remote: RemoteRef::Pop {
            uidl: uidl.to_owned(),
        },
        raw: raw.replace('\n', "\r\n").into_bytes(),
    }
}

async fn absorb_in(store: &Store, role: MailboxRole, arrivals: Vec<Arrival>) -> Vec<Message> {
    let absorbed = absorb_counted(
        store,
        acct_account(),
        Destination {
            mailbox: inbox(),
            role,
            came: mail_core::Came::Kept,
        },
        None,
        arrivals,
        false,
        now(),
    )
    .await
    .unwrap();
    absorbed
        .patch
        .changes
        .into_iter()
        .filter_map(|change| match change {
            Change::MessageUpsert(message) => Some(*message),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_batch_threads_within_itself_and_onto_what_is_stored() {
    let (_dir, store) = store().await;
    let first = absorb_in(
        &store,
        MailboxRole::Inbox,
        vec![pop(
            "1",
            "From: a@example.test\nSubject: plan\nMessage-ID: <root@example.test>\n\nroot\n",
        )],
    )
    .await;
    let batch = absorb_in(
        &store,
        MailboxRole::Inbox,
        vec![
            // Answers the stored root.
            pop(
                "2",
                "From: b@example.test\nSubject: Re: plan\nMessage-ID: <r1@example.test>\n\
                 In-Reply-To: <root@example.test>\nReferences: <root@example.test>\n\nr1\n",
            ),
            // Answers the one before it, in this same batch.
            pop(
                "3",
                "From: a@example.test\nSubject: Re: plan\nMessage-ID: <r2@example.test>\n\
                 In-Reply-To: <r1@example.test>\nReferences: <root@example.test> <r1@example.test>\n\nr2\n",
            ),
            // Nothing to do with it.
            pop(
                "4",
                "From: c@example.test\nSubject: lunch\nMessage-ID: <other@example.test>\n\nother\n",
            ),
        ],
    )
    .await;
    assert_eq!(batch.len(), 3);
    assert_eq!(batch[0].thread, first[0].thread);
    assert_eq!(batch[1].thread, first[0].thread);
    assert_ne!(batch[2].thread, first[0].thread);
    let ids: BTreeSet<_> = first.iter().chain(&batch).map(|m| m.id).collect();
    assert_eq!(ids.len(), 4, "every message has an id of its own");
    assert!(
        batch
            .iter()
            .all(|m| m.read == ReadState::Unread && m.star == Star::Unstarred)
    );
}

#[tokio::test]
async fn bytes_are_stored_once_whoever_names_them_and_attachments_are_inside_them() {
    let (_dir, store) = store().await;
    let raw = "From: a@example.test\nSubject: pic\nMessage-ID: <pic@example.test>\n\
               MIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"b\"\n\n\
               --b\nContent-Type: text/plain\n\nlook\n\
               --b\nContent-Type: application/octet-stream; name=\"x.bin\"\n\
               Content-Disposition: attachment; filename=\"x.bin\"\n\
               Content-Transfer-Encoding: base64\n\nAAECAwQF\n--b--\n";
    let stored = absorb_in(
        &store,
        MailboxRole::Inbox,
        vec![pop("1", raw), pop("2", raw)],
    )
    .await;
    // The same bytes under two addresses are one message.
    assert_eq!(stored.len(), 1, "{stored:?}");
    let message = &stored[0];
    let Body::Present { raw: blob, .. } = &message.body else {
        panic!("a whole message has its body");
    };
    let held = in_read!(store, |read| mail_store::blob::get(&mut read, blob)
        .await
        .unwrap());
    assert_eq!(held, Some(raw.replace('\n', "\r\n").into_bytes()));
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].content,
        PartContent::Inside { index: 0 },
        "a part the message carries is inside it, not stored again"
    );
    assert_eq!(message.attachments[0].size, 6);
}

/// The certificates the store holds.
async fn certs(store: &Store) -> Vec<SmimeCert> {
    in_read!(store, |read| mail_store::key::smime::list(&mut read)
        .await
        .unwrap())
}

fn alice() -> email_crypto::smime::Identity {
    identity(
        pki(),
        &Person::new("Alice", &["alice@example.test"], 10, 1001),
    )
}

fn signed(from_header: &str, by: &email_crypto::smime::Identity) -> Vec<u8> {
    smime::sign(
        &message(from_header, "me@example.test", DATE),
        by,
        email_crypto::testing::smime::now(),
        &Options::default().with_boundary_prefix("mailo"),
        &mut rng(7),
    )
    .unwrap()
}

async fn arrive_signed(store: &Store, role: MailboxRole, raw: Vec<u8>, uidl: &str) {
    absorb_into(
        store,
        acct_account(),
        Destination {
            mailbox: inbox(),
            role,
            came: mail_core::Came::Kept,
        },
        None,
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw,
        }],
        false,
        jiff::Timestamp::try_from(email_crypto::testing::smime::now()).unwrap(),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_signers_certificate_is_kept_when_mail_from_its_address_proves_the_key() {
    let (_dir, store) = store().await;
    assert!(certs(&store).await.is_empty());
    arrive_signed(
        &store,
        MailboxRole::Inbox,
        signed("alice@example.test", &alice()),
        "a",
    )
    .await;
    let kept = certs(&store).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].fingerprint, alice().cert().fingerprint());
    assert_eq!(kept[0].source, CertSource::Received);
}

#[tokio::test]
async fn a_certificate_is_not_kept_for_mail_from_another_address_or_from_our_own_copies() {
    let (_dir, store) = store().await;
    // Signed by Alice's key but claiming to be from someone her certificate is not for.
    arrive_signed(
        &store,
        MailboxRole::Inbox,
        signed("mallory@example.test", &alice()),
        "m",
    )
    .await;
    // Our own Sent and Drafts copies teach nothing.
    arrive_signed(
        &store,
        MailboxRole::Sent,
        signed("alice@example.test", &alice()),
        "s",
    )
    .await;
    arrive_signed(
        &store,
        MailboxRole::Drafts,
        signed("alice@example.test", &alice()),
        "d",
    )
    .await;
    assert!(certs(&store).await.is_empty());
}
