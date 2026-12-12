//! Gmail's own thread id, from the survey to the thread a message lands in.
//!
//! The messages share nothing a header could join them on: each has its own `Message-ID`, no
//! `References` and a subject of its own. Only `X-GM-THRID` says which belong together.

use crate::fixture::{acct_account, inbox, now, store};
use crate::gmail_labels::survey;
use mail_core::Store;
use mail_core::runtime::{Arrival, assemble};
use mail_domain::*;

fn remote(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

/// Writes what a survey found, in the inbox of [`acct_account`].
async fn ingest(store: &Store, found: Ingest) {
    mail_core::runtime::pass::hold_folder(store, &inbox())
        .await
        .unwrap();
    mail_core::write::ingest(store, &acct_account(), found, &[], jiff::Timestamp::now())
        .await
        .unwrap();
}

/// What the server answers to a survey of `uids`, each with the thread id beside it.
fn surveyed(rows: &[(u32, &str)]) -> Ingest {
    let fetches: String = rows
        .iter()
        .enumerate()
        .map(|(n, (uid, thrid))| {
            format!(
                "* {} FETCH (UID {uid} FLAGS () RFC822.SIZE 100 X-GM-LABELS () X-GM-THRID {thrid})\r\n",
                n + 1
            )
        })
        .collect();
    survey(&[
        "* OK Gimap ready\r\n",
        "a001 OK authenticated\r\n",
        "* OK [UIDVALIDITY 1] UIDs valid.\r\n* OK [UIDNEXT 99] next\r\na002 OK [READ-ONLY] done\r\n",
        &format!("{fetches}a003 OK Success\r\n"),
    ])
}

async fn arrive(store: &Store, uid: u32) -> Fetched {
    let raw = format!(
        "From: ada@example.test\r\nTo: me@example.test\r\nSubject: topic {uid}\r\n\
         Message-ID: <m{uid}@example.test>\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\n\r\nbody {uid}\r\n"
    );
    let assembly = assemble(
        store,
        acct_account(),
        inbox(),
        MailboxRole::Inbox,
        None,
        vec![Arrival {
            remote: remote(uid),
            raw: raw.into_bytes(),
        }],
        now(),
    )
    .await
    .unwrap();
    let fetched = assembly.ingest.messages[0].clone();
    assembly.write(store, &acct_account(), now()).await.unwrap();
    fetched
}

#[tokio::test]
async fn messages_gmail_threads_together_are_one_thread_with_nothing_else_to_join_them() {
    let (_dir, store) = store().await;

    let seen = surveyed(&[(10, "111"), (11, "111"), (12, "222")]);
    assert_eq!(seen.provider_threads.len(), 3, "the survey carried no ids");
    ingest(&store, seen).await;

    let a = arrive(&store, 10).await;
    let b = arrive(&store, 11).await;
    let c = arrive(&store, 12).await;
    assert_eq!(a.message.thread, b.message.thread);
    assert_ne!(a.message.thread, c.message.thread);

    // A reply in the same Gmail thread, arriving on a later pass, joins what is stored.
    ingest(&store, surveyed(&[(13, "111")])).await;
    let later = arrive(&store, 13).await;
    assert_eq!(later.message.thread, a.message.thread);
}

#[tokio::test]
async fn without_a_thread_id_such_messages_stay_apart() {
    let (_dir, store) = store().await;
    let a = arrive(&store, 20).await;
    let b = arrive(&store, 21).await;
    assert_ne!(a.message.thread, b.message.thread);
}
