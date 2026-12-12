//! What a message with very many parts costs on the way in.
//!
//! Written looking for an amplification: a small message that makes the client do a large amount
//! of work is a denial of service anyone can post, and a mail client accepts input from
//! strangers by definition. The answer is that there isn't one — the cost is linear in the size
//! of the message and the blob store collapses repeated parts by content — but "we checked" is
//! only worth anything if it keeps being checked, so the measurements are assertions.

use crate::fixture::{acct_account, now, store};
use mail_core::Store;
use mail_core::fixtures::seed::{self, Table};
use mail_core::runtime::{Arrival, absorb};
use mail_domain::*;
use std::time::Instant;

/// A multipart message with `parts` attachments. `unique` decides whether their contents differ,
/// which is what defeats the blob store's content addressing.
fn flood(parts: usize, unique: bool) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(
        b"From: a@b.test\r\nSubject: s\r\nMessage-ID: <f@b.test>\r\nMIME-Version: 1.0\r\n",
    );
    m.extend_from_slice(b"Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n");
    for i in 0..parts {
        m.extend_from_slice(b"--b\r\nContent-Type: application/octet-stream\r\n");
        m.extend_from_slice(
            format!("Content-Disposition: attachment; filename=\"f{i}\"\r\n\r\n").as_bytes(),
        );
        if unique {
            m.extend_from_slice(format!("part-{i}-unique\r\n").as_bytes());
        } else {
            m.extend_from_slice(b"x\r\n");
        }
    }
    m.extend_from_slice(b"--b--\r\n");
    m
}

/// The most attachments a message is read with: `mail-parser` reads at most 10,000 parts by
/// default, and the multipart that holds them is one of them.
const MOST: usize = 9_999;

async fn ingest(store: &Store, raw: Vec<u8>) {
    absorb(
        store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: "u1".to_owned(),
            },
            raw,
        }],
        false,
        now(),
    )
    .await
    .expect("a message with many parts is still a message");
}

async fn blob_rows(store: &Store) -> u64 {
    seed::count(store, Table::Blob).await
}

#[tokio::test]
async fn the_most_parts_cost_one_blob_and_no_more() {
    // Linear, which is the property that matters: the work is bounded by the size of the
    // message, so the worst a sender can do is send a big message. Anything superlinear here
    // would be a message that costs more to receive than to write.
    let (_dir, store) = store().await;
    let raw = flood(MOST, true);
    let started = Instant::now();
    ingest(&store, raw).await;
    let elapsed = started.elapsed();

    let message = seed::count(&store, Table::Message).await;
    assert_eq!(message, 1, "one message, however many parts it has");
    // The parts are places in the raw message, which is the one blob.
    assert_eq!(blob_rows(&store).await, 1);
    // Measured at about 0.4s; this catches a change of complexity, not a slow machine.
    assert!(
        elapsed.as_secs() < 5,
        "{MOST} parts took {elapsed:?}, which is not linear"
    );
}

#[tokio::test]
async fn the_most_identical_parts_cost_one_blob_and_each_is_reachable() {
    // The blob store is content-addressed, so the obvious flood — one byte repeated — collapses
    // to a single stored part. Worth pinning: it is the difference between a hostile message
    // costing what it weighs and costing what it claims.
    let (_dir, store) = store().await;
    ingest(&store, flood(MOST, false)).await;
    assert_eq!(
        blob_rows(&store).await,
        1,
        "one blob: the raw message, and no copy of any part"
    );

    // Cheapness must not have cost correctness: each of them is a separate
    // attachment with its own name, even where the bytes are shared.
    let id = seed::message_ids(&store, &acct_account()).await.remove(0);
    let message =
        mail_core::fixtures::in_read!(store, |read| mail_core::read::message(&mut read, id)
            .await
            .unwrap()
            .unwrap());
    assert_eq!(message.attachments.len(), MOST, "reachable: every part");
    assert_eq!(message.attachments[0].name, "f0", "reachable: the first");
    assert_eq!(
        message.attachments[MOST - 1].name,
        format!("f{}", MOST - 1),
        "reachable: the last"
    );
    assert_eq!(
        message.attachments[MOST - 1].content,
        mail_domain::PartContent::Inside {
            index: u32::try_from(MOST - 1).unwrap()
        },
        "reachable: each part is its place in the message"
    );
}

#[test]
fn the_most_parts_are_all_read_and_one_more_is_said() {
    // Past the most parts the parser reads it stops and keeps what it had, so the message is
    // shown short of its end; that is said to the person, never left for them to notice.
    assert!(
        !mail_domain::mime::parse(&flood(MOST, false))
            .unwrap()
            .cut_short
    );
    let over = mail_domain::mime::parse(&flood(MOST + 1, false)).unwrap();
    assert!(over.cut_short, "one part past the most is not all read");
    assert!(over.attachments.len() < MOST + 1);
}

#[test]
fn a_message_nested_deeper_than_is_read_is_said_to_be_cut_short() {
    let nested = |depth: usize| {
        let mut m = b"From: a@b.test\r\nSubject: s\r\nMIME-Version: 1.0\r\n".to_vec();
        for level in 0..depth {
            m.extend_from_slice(
                format!(
                    "Content-Type: multipart/mixed; boundary=\"b{level}\"\r\n\r\n--b{level}\r\n"
                )
                .as_bytes(),
            );
        }
        m.extend_from_slice(b"Content-Type: text/plain\r\n\r\nthe bottom\r\n");
        m
    };
    assert!(!mail_domain::mime::parse(&nested(3)).unwrap().cut_short);
    assert!(mail_domain::mime::parse(&nested(200)).unwrap().cut_short);
}
