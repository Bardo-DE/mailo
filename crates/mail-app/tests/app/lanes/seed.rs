//! The store every lane starts from: one POP3 account with its identity and capabilities, and
//! an inbox of four conversations from named senders, so the contact book knows them.

use mail_core::fixtures::seed;
use mail_core::{Arrival, Store, absorb};
use mail_domain::*;
use std::path::Path;
use std::sync::Arc;

/// The one account the store holds.
pub use crate::store::acct_account as account;

/// The account's own address.
pub const ME: &str = "me@example.test";

/// The seeded inbox, newest first: (sender, subject). Every sender is named, so the contact
/// book learns them as mail teaches it.
pub const INBOX: [(&str, &str); 4] = [
    (
        "Ada Lovelace <ada@example.test>",
        "Flight to the conference",
    ),
    (
        "Grace Hopper <grace@example.test>",
        "The invoice for September",
    ),
    ("Alan Turing <alan@example.test>", "Lunch on Thursday"),
    (
        "Edsger Dijkstra <edsger@example.test>",
        "Notes from the review",
    ),
];

/// Deliver `raw` into the Inbox as POP3 does, `uidl` naming it.
pub async fn deliver(store: &Store, uidl: &str, raw: &str) {
    absorb(
        store,
        account(),
        MailboxRef {
            account: account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: raw.as_bytes().to_vec(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is absorbed");
}

/// A date header `hours` before now.
pub fn hours_ago(hours: i64) -> String {
    jiff::fmt::rfc2822::to_string(
        &(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(hours))
            .to_zoned(jiff::tz::TimeZone::UTC),
    )
    .expect("a date")
}

/// Add the account `id`, at `address`, with an identity named Me.
pub async fn with_account(store: &Store, id: mail_domain::AccountId, address: &str) {
    seed::add(store, &id, address).await;
    seed::add_identity(store, &id, address, IsDefault::Default).await;
    mail_core::identity::set_name(store, id, "Me")
        .await
        .expect("the identity is named");
}

/// A store in `dir` with one account, its identity and capabilities, and [`INBOX`].
pub async fn seeded(dir: &Path) -> Arc<Store> {
    let store = Store::open(&dir.join("mail.db"))
        .await
        .expect("the store opens");
    with_account(&store, account(), ME).await;
    let caps = AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::DropInbox,
        folders: FolderRoles::default(),
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Yes,
        connections: ConnectionBudget::default(),
        observed_at: jiff::Timestamp::now(),
    };
    seed::set_caps(&store, &account(), &caps).await;
    for (n, (from, subject)) in INBOX.iter().enumerate() {
        let raw = format!(
            "From: {from}\r\nTo: Me <{ME}>\r\nSubject: {subject}\r\nDate: {}\r\n\
             Message-ID: <seed{n}@example.test>\r\n\r\nThe body of {subject}.\r\n",
            hours_ago(n as i64 + 1)
        );
        deliver(&store, &format!("seed{n}"), &raw).await;
    }
    Arc::new(store)
}

/// The copy of a sent message in the Sent folder, as the next sync after the send brings it.
pub async fn sent_copy(store: &Store, uidl: &str, raw: &[u8]) {
    mail_core::absorb_into(
        store,
        account(),
        mail_core::Destination {
            mailbox: MailboxRef {
                account: account(),
                path: "Sent".to_owned(),
            },
            role: MailboxRole::Sent,
            came: mail_core::Came::Kept,
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: raw.to_vec(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the Sent copy is absorbed");
}
