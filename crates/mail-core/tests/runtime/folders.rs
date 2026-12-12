//! Which mailboxes a sync fetches, and what a message remembers about where it came from.
//!
//! A message is listed under the role of the folder it was absorbed from, so mail a person sent
//! from their phone is in Sent and not among the mail they received, and archived mail is in
//! Archive and not in the inbox.

use crate::fixture::{acct_account, now, store};
use mail_core::Store;
use mail_core::fixtures::{in_read, seed};
use mail_core::runtime::{Arrival, Destination, absorb_into};
use mail_domain::*;

async fn deliver(store: &Store, path: &str, role: MailboxRole, uidl: &str, subject: &str) {
    absorb_into(
        store,
        acct_account(),
        Destination {
            mailbox: MailboxRef {
                account: acct_account(),
                path: path.to_owned(),
            },
            role,
        },
        None,
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: format!(
                "From: a@example.test\r\nSubject: {subject}\r\n\
                 Message-ID: <{uidl}@example.test>\r\n\r\nbody\r\n"
            )
            .into_bytes(),
        }],
        false,
        now(),
    )
    .await
    .unwrap();
}

async fn subjects(store: &Store, role: MailboxRole) -> Vec<String> {
    let query = Query {
        filter: Filter::InMailbox(role),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    };
    in_read!(store, |read| mail_core::read::threads(
        &mut read,
        &query,
        now()
    )
    .await
    .unwrap())
    .items
    .into_iter()
    .map(|t| t.subject)
    .collect()
}

#[tokio::test]
async fn a_message_from_sent_is_in_sent_and_not_in_the_inbox() {
    // The whole point. Absorbed as Inbox whatever folder it came from, mail the user sent would
    // be listed among the mail they received, and archiving it would be the only way to make it
    // go away — an operation that means something else entirely.
    let (_dir, store) = store().await;
    deliver(&store, "INBOX", MailboxRole::Inbox, "u1", "arrived").await;
    deliver(
        &store,
        "[Gmail]/Sent Mail",
        MailboxRole::Sent,
        "u2",
        "I sent this",
    )
    .await;

    assert_eq!(subjects(&store, MailboxRole::Inbox).await, vec!["arrived"]);
    assert_eq!(
        subjects(&store, MailboxRole::Sent).await,
        vec!["I sent this"]
    );
}

/// Archived mail lands in Archive. A user folder the server did not flag is not synced today,
/// but if it ever is, its mail must land somewhere the user looks rather than vanishing into a
/// role that has no place: the inbox.
#[tokio::test]
async fn mail_lands_under_its_folders_role_or_else_in_the_inbox() {
    for (path, role, subject) in [
        ("[Gmail]/All Mail", MailboxRole::Archive, "old thread"),
        ("Work/Projects", MailboxRole::Inbox, "a project"),
    ] {
        let (_dir, store) = store().await;
        deliver(&store, path, role, "u1", subject).await;
        assert_eq!(subjects(&store, role).await, vec![subject], "{path}");
        if role != MailboxRole::Inbox {
            assert!(
                subjects(&store, MailboxRole::Inbox).await.is_empty(),
                "{path}"
            );
        }
    }
}

#[tokio::test]
async fn a_message_in_two_folders_is_stored_once_and_keeps_the_first_role() {
    // Gmail files by label: the same message is in INBOX and in All Mail under different uids.
    // Identity is `MessageKey`, so it is stored once — and `Message.mailbox` is *one* role, so
    // the second folder to see it does not move it.
    //
    // That is why `sync::to_sync` fetches Sent and not Archive. A pass over All Mail would
    // otherwise be a pass that marks inbox mail archived, and the user's inbox would empty
    // itself. Fixing it properly means a message carrying a set of mailboxes rather than one,
    // which is a domain change; this test is here so the limitation is written down in a place
    // that fails if the model changes underneath it.
    let (_dir, store) = store().await;
    let raw = "From: a@example.test\r\nSubject: both\r\n\
               Message-ID: <both@example.test>\r\n\r\nbody\r\n";
    for (path, role, uid) in [
        ("INBOX", MailboxRole::Inbox, 1u32),
        ("[Gmail]/All Mail", MailboxRole::Archive, 2),
    ] {
        absorb_into(
            &store,
            acct_account(),
            Destination {
                mailbox: MailboxRef {
                    account: acct_account(),
                    path: path.to_owned(),
                },
                role,
            },
            None,
            vec![Arrival {
                remote: RemoteRef::Imap {
                    mailbox: path.to_owned(),
                    uidvalidity: 1,
                    uid,
                },
                raw: raw.as_bytes().to_vec(),
            }],
            false,
            now(),
        )
        .await
        .unwrap();
    }

    let count = seed::count(&store, seed::Table::Message).await;
    assert_eq!(count, 1, "the same message was stored twice");
    assert_eq!(
        subjects(&store, MailboxRole::Inbox).await,
        vec!["both"],
        "the folder it was first seen in is where it stays"
    );
    assert!(
        subjects(&store, MailboxRole::Archive).await.is_empty(),
        "one role per message, so it cannot be in both"
    );
}
