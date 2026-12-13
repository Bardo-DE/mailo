//! What keeping each attachment next to the raw message costs, measured: nothing.
//!
//! A message's parts are kept as places in its raw bytes (`PartContent::Inside`), and the store
//! keeps a long base64 part as a blob of its own cut out of the message's. So the blobs the store
//! holds are the raw messages and the parts cut out of them, and no attachment is on disk a
//! second time, whether the mailbox is plain text, HTML or heavy with attachments from 50 KB to
//! 5 MB. Run with `--no-capture` to see the table.

use crate::fixture::{acct_account, now, store};
use base64::Engine;
use mail_core::Store;
use mail_core::fixtures::seed::{self, Table};
use mail_core::runtime::{Arrival, absorb};
use mail_domain::*;

/// `len` bytes that do not repeat, so the blob store cannot fold them together.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn message(n: usize, html: Option<usize>, attached: &[usize]) -> Vec<u8> {
    let mut m = format!(
        "From: a{n}@b.test\r\nTo: me@example.test\r\nSubject: m{n}\r\nMessage-ID: <m{n}@b.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n"
    )
    .into_bytes();
    m.extend_from_slice(b"--b\r\nContent-Type: text/plain\r\n\r\nhello\r\n");
    if let Some(len) = html {
        m.extend_from_slice(b"--b\r\nContent-Type: text/html\r\n\r\n");
        m.extend_from_slice(&b"<p>hello world</p>".repeat(len / 18));
        m.extend_from_slice(b"\r\n");
    }
    for (i, len) in attached.iter().enumerate() {
        let body = noise(*len, (n * 31 + i) as u64);
        m.extend_from_slice(
            format!(
                "--b\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\n\
                 Content-Disposition: attachment; filename=\"f{n}-{i}.bin\"\r\n\r\n"
            )
            .as_bytes(),
        );
        let b64 = base64::engine::general_purpose::STANDARD.encode(body);
        for line in b64.as_bytes().chunks(76) {
            m.extend_from_slice(line);
            m.extend_from_slice(b"\r\n");
        }
    }
    m.extend_from_slice(b"--b--\r\n");
    m
}

async fn ingest(store: &Store, raws: Vec<Vec<u8>>) {
    let arrivals = raws
        .into_iter()
        .enumerate()
        .map(|(i, raw)| Arrival {
            remote: RemoteRef::Pop {
                uidl: format!("u{i}"),
            },
            raw,
        })
        .collect();
    absorb(
        store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        arrivals,
        false,
        now(),
    )
    .await
    .unwrap();
}

/// The blobs held beyond the one raw message each message has and the parts cut out of them, as
/// a share of the blobs held, in percent.
async fn report(name: &str, raws: Vec<Vec<u8>>) -> f64 {
    let (_dir, store) = store().await;
    let wire: usize = raws.iter().map(Vec::len).sum();
    ingest(&store, raws).await;
    let total = seed::count(&store, Table::Blob).await;
    let raw = seed::count(&store, Table::Message).await;
    // Every attachment here is bytes of its own, so each part cut out is a blob of its own.
    let cut = seed::count(&store, Table::BlobCut).await;
    let extra = total - raw - cut;
    let share = extra as f64 / total as f64 * 100.0;
    println!(
        "{name:<18} wire {wire:>9} B  blobs {total:>5}  raw {raw:>5}  cut {cut:>5}  second copies {extra:>5}  = {share:.1}% of blobs"
    );
    share
}

#[tokio::test]
async fn the_second_copy_of_attachments_is_measured() {
    let plain: Vec<_> = (0..300).map(|n| message(n, None, &[])).collect();
    let html: Vec<_> = (0..150).map(|n| message(n, Some(20_000), &[])).collect();
    let sizes = [50_000, 200_000, 1_000_000, 5_000_000];
    let heavy: Vec<_> = (0..24)
        .map(|n| message(n, Some(5_000), &[sizes[n % 4]]))
        .collect();
    let mixed: Vec<_> = (0..300)
        .map(|n| message(n, Some(5_000), &[]))
        .chain((300..330).map(|n| message(n, None, &[sizes[n % 3]])))
        .collect();

    let a = report("plain", plain).await;
    let b = report("html", html).await;
    let c = report("attachment-heavy", heavy).await;
    let d = report("mixed mailbox", mixed).await;
    for share in [a, b, c, d] {
        assert_eq!(
            share, 0.0,
            "a part is kept inside its message, not stored again"
        );
    }
}
